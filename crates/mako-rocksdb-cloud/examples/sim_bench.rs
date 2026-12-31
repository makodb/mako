//! Driven by scripts/measure_s3_sim.py. Each invocation owns an empty temporary
//! directory and a single private DB. The runner meters S3 and local disk.
#[cfg(not(feature = "s3-sim"))]
fn main() {}

#[cfg(feature = "s3-sim")]
#[path = "../../mako-rocksdb-store/src/options.rs"]
mod options;

#[cfg(feature = "s3-sim")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    bench::run()?;
    // Linux wait4 may include the Python parent's resident pages between
    // fork and exec. VmHWM belongs to this executable's address space.
    let kib = std::fs::read_to_string("/proc/self/status")?
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|value| value.split_whitespace().next())
        .ok_or("missing Linux resident high-water mark")?
        .parse::<u64>()?;
    println!("counter peak_rss_bytes {}", kib * 1024);
    Ok(())
}

#[cfg(feature = "s3-sim")]
mod bench {
    use mako_rocksdb_cloud::{checkpoint, Simulator};
    use rocksdb::{
        checkpoint::Checkpoint, statistics::Ticker, BlockBasedOptions, Cache, DBRecoveryMode,
        IteratorMode, Options, ReadOptions, WriteBatch, WriteOptions, DB,
    };
    use std::{env, error::Error, path::PathBuf, time::Instant};

    type Result<T> = std::result::Result<T, Box<dyn Error>>;

    fn measure(
        name: &str,
        count: usize,
        mut operation: impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        let mut ns = Vec::with_capacity(count);
        let phase = Instant::now();
        for i in 0..count {
            let start = Instant::now();
            operation(i)?;
            ns.push(start.elapsed().as_nanos());
        }
        let wall = phase.elapsed().as_nanos();
        ns.sort_unstable();
        let percentile = |p: usize| ns[(p * count).div_ceil(100) - 1];
        println!(
            "phase {name} {count} {wall} {} {}",
            percentile(50),
            percentile(99)
        );
        Ok(())
    }

    fn options() -> Result<Options> {
        let mut o = super::options::database()?;
        o.set_use_fsync(true);
        o.set_paranoid_checks(true);
        o.set_track_and_verify_wals_in_manifest(true);
        o.set_wal_recovery_mode(DBRecoveryMode::AbsoluteConsistency);
        o.set_atomic_flush(true);
        o.set_max_manifest_file_size(4 * 1024 * 1024);
        o.enable_statistics();
        Ok(o)
    }

    fn key(i: usize, missing: bool) -> [u8; 8] {
        (2 * i as u64 + u64::from(missing)).to_be_bytes()
    }

    fn read(db: &DB, values: &[Vec<u8>], i: usize, missing: bool) -> Result<()> {
        let value = db.get(key(i, missing))?;
        let expected = (!missing).then_some(values[i].as_slice());
        if value.as_deref() != expected {
            return Err(format!("read mismatch for key {i}, missing={missing}").into());
        }
        Ok(())
    }

    // A separate, freshly created column family allows us to select the actual
    // table factory. DB::open_cf creates default family-specific options.
    fn probe(db: &DB, values: &[Vec<u8>], capacity: usize, ahead: usize) -> Result<()> {
        let mut opts = Options::default();
        if capacity != 0 {
            let mut table = BlockBasedOptions::default();
            table.set_block_cache(&Cache::new_lru_cache(capacity));
            opts.set_block_based_table_factory(&table);
        }
        db.create_cf("probe", &opts)?;
        let cf = db.cf_handle("probe").ok_or("missing probe family")?;
        let actual = db
            .property_int_value_cf(&cf, "rocksdb.block-cache-capacity")?
            .ok_or("missing cache capacity")?;
        if capacity != 0 && actual != capacity as u64 {
            return Err("unexpected block cache capacity".into());
        }
        println!("counter cache_capacity_bytes {actual}");
        println!("counter explicit_readahead_bytes {ahead}");
        let mut batch = WriteBatch::default();
        for (i, value) in values.iter().enumerate() {
            batch.put_cf(&cf, key(i, false), value);
        }
        let mut write = WriteOptions::default();
        write.set_sync(true);
        db.write_opt(batch, &write)?;
        db.flush_cf(&cf)?;
        measure("scan", 1, |_| {
            let mut opts = ReadOptions::default();
            opts.fill_cache(false);
            opts.set_readahead_size(ahead);
            let mut rows = db.iterator_cf_opt(&cf, opts, IteratorMode::Start);
            for (i, value) in values.iter().enumerate() {
                let (k, v) = rows.next().ok_or("short scan")??;
                if *k != key(i, false) || *v != **value {
                    return Err("unexpected scan contents".into());
                }
            }
            if rows.next().is_some() {
                return Err("unexpected scan tail".into());
            }
            Ok(())
        })?;
        for pass in ["first_pass", "warm_pass"] {
            measure(pass, values.len(), |i| {
                if db.get_cf(&cf, key(i, false))?.as_ref() != Some(&values[i]) {
                    return Err("unexpected point read".into());
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub fn run() -> Result<()> {
        let mut args = env::args().skip(1);
        let root = PathBuf::from(args.next().ok_or("missing directory")?);
        let port: u16 = args.next().ok_or("missing simulator port")?.parse()?;
        let count: usize = args.next().ok_or("missing count")?.parse()?;
        let bytes: usize = args.next().ok_or("missing value length")?.parse()?;
        if !(2..=1_000_000).contains(&count) || bytes < 8 || count.saturating_mul(bytes) > 128 << 20
        {
            return Err("invalid workload dimensions".into());
        }
        let prefix = args.next().ok_or("missing isolated prefix")?;
        let s3 = (port != 0)
            .then(|| Simulator::new(port, "mako-sim", &prefix))
            .transpose()?;
        let path = root.join("work");
        let saved = root.join("checkpoint");
        let mut values: Vec<Vec<u8>> = (0..count)
            .map(|i| {
                let mut seed = i as u64 + 1;
                (0..bytes)
                    .map(|_| {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        (seed >> 56) as u8
                    })
                    .collect()
            })
            .collect();
        let mut write = WriteOptions::default();
        write.set_sync(true);
        let mut opts = options()?;
        opts.create_if_missing(true);
        opts.set_error_if_exists(true);
        let db = match &s3 {
            Some(sim) => sim.open(&path, opts.clone(), true)?,
            None => DB::open_cf(&opts, &path, ["default"])?,
        };
        if let Some(capacity) = args.next() {
            return probe(
                &db,
                &values,
                capacity.parse()?,
                args.next().ok_or("missing readahead")?.parse()?,
            );
        }
        measure("insert", count, |i| {
            db.put_opt(key(i, false), &values[i], &write)?;
            Ok(())
        })?;
        measure("flush_insert", 1, |_| {
            db.flush()?;
            Ok(())
        })?;
        measure("overwrite", count / 2, |i| {
            let i = i * 2;
            values[i][0] ^= 0xff;
            db.put_opt(key(i, false), &values[i], &write)?;
            Ok(())
        })?;
        measure("flush_overwrite", 1, |_| {
            db.flush()?;
            Ok(())
        })?;
        measure("compact", 1, |_| {
            db.compact_range(None::<&[u8]>, None::<&[u8]>);
            if db.property_int_value("rocksdb.background-errors")? != Some(0)
                || opts.get_ticker_count(Ticker::CompactWriteBytes) == 0
            {
                return Err("manual compaction failed or produced no output".into());
            }
            Ok(())
        })?;
        measure("checkpoint", 1, |_| {
            if s3.is_some() {
                checkpoint(&db, &saved)?;
            } else {
                Checkpoint::new(&db)?.create_checkpoint(&saved)?;
            }
            Ok(())
        })?;
        drop(db);
        for (name, ticker) in [
            ("compaction_read_bytes", Ticker::CompactReadBytes),
            ("compaction_write_bytes", Ticker::CompactWriteBytes),
            ("flush_write_bytes", Ticker::FlushWriteBytes),
        ] {
            println!("counter {name} {}", opts.get_ticker_count(ticker));
        }
        let mut reader = None;
        measure("cold_open", 1, |_| {
            reader = Some(match &s3 {
                Some(sim) => sim.open(&root.join("cold"), options()?, false)?,
                None => DB::open_cf(&options()?, &path, ["default"])?,
            });
            Ok(())
        })?;
        let reader = reader.ok_or("missing reader")?;
        measure("first_pass", count, |i| read(&reader, &values, i, false))?;
        measure("warm_pass", count, |i| read(&reader, &values, i, false))?;
        measure("missing", count, |i| read(&reader, &values, i, true))?;
        drop(reader);
        let copy = DB::open_for_read_only(&options()?, &saved, false)?;
        for i in 0..count {
            read(&copy, &values, i, false)?;
            read(&copy, &values, i, true)?;
        }
        Ok(())
    }
}
