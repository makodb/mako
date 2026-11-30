//! Native scan ABI and transport-byte adapters. Production cursor/range/page
//! decisions and decoded-order contracts live in the same-source checked core.
use crate::full_scan_core as checked;
use crate::types::Status;
use checked::{BoundRequest, FullScan, Page, Request, ScanIdentity};
#[cfg(test)]
use checked::{Maximum, PAGE_CAPACITY, PAGE_ROWS, REQUEST_CAPACITY};

fn check(status: Status) -> Result<(), Status> {
    if status == Status::Ok {
        Ok(())
    } else {
        Err(status)
    }
}

impl FullScan {
    fn consume(
        &mut self,
        bytes: &[u8],
        mut callback: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<bool, Status> {
        let mut page = self.begin_page(bytes)?;
        while let Some((key, value)) = page.next()? {
            if !callback(key, value) {
                page.stop();
                break;
            }
        }
        self.finish_page(&page)
    }
}

// Native pointer and callback adapters are the narrow ABI boundary, not engine
// admission or a trusted statement that storage is complete.
#[allow(unsafe_code)]
mod ffi {
    use super::*;
    use std::ffi::c_void;
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Bytes {
        data: *const u8,
        len: usize,
    }
    impl Bytes {
        unsafe fn slice<'a>(self) -> Result<&'a [u8], Status> {
            if self.len == 0 {
                return Ok(&[]);
            }
            if self.data.is_null() || self.len > isize::MAX as usize {
                return Err(Status::Invalid);
            }
            Ok(std::slice::from_raw_parts(self.data, self.len))
        }
        fn from_slice(bytes: &[u8]) -> Self {
            Self {
                data: bytes.as_ptr(),
                len: bytes.len(),
            }
        }
    }
    #[repr(C)]
    pub struct Bounds {
        lo: Bytes,
        hi: Bytes,
        cursor: Bytes,
        has_hi: u32,
        has_cursor: u32,
        reverse: u32,
    }
    #[repr(C)]
    pub struct Identity {
        transaction: crate::types::TxnId,
        grant: crate::types::Grant,
        snapshot_version: u64,
        table: u64,
        fixed_coordinate: u32,
        coordinate: Bytes,
    }
    impl Identity {
        unsafe fn decode(&self) -> Result<ScanIdentity, Status> {
            if self.fixed_coordinate > 1
                || self.coordinate.len > 64
                || (self.fixed_coordinate == 0 && self.coordinate.len != 0)
            {
                return Err(Status::Invalid);
            }
            let coordinate = self.coordinate.slice()?;
            Ok(ScanIdentity {
                transaction: self.transaction,
                grant: self.grant,
                table: self.table,
                snapshot_version: self.snapshot_version,
                fixed_coordinate: self.fixed_coordinate != 0,
                coordinate: coordinate.to_vec(),
            })
        }
    }
    unsafe fn output<'a>(data: *mut u8, size: usize) -> Result<&'a mut [u8], Status> {
        if data.is_null() || size > isize::MAX as usize {
            return Err(Status::Invalid);
        }
        Ok(std::slice::from_raw_parts_mut(data, size))
    }
    fn status(result: Result<(), Status>) -> u32 {
        result.err().unwrap_or(Status::Ok) as u32
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_full_scan_new(
        bounds: Bounds,
        identity: *const Identity,
        out: *mut *mut FullScan,
    ) -> u32 {
        status((|| {
            let identity = identity.as_ref().ok_or(Status::Invalid)?;
            if out.is_null() || bounds.has_hi > 1 || bounds.has_cursor > 1 || bounds.reverse > 1 {
                return Err(Status::Invalid);
            }
            let request = Request {
                lo: bounds.lo.slice()?.to_vec(),
                hi: if bounds.has_hi != 0 {
                    Some(bounds.hi.slice()?.to_vec())
                } else {
                    None
                },
                cursor: if bounds.has_cursor != 0 {
                    Some(bounds.cursor.slice()?.to_vec())
                } else {
                    None
                },
                reverse: bounds.reverse != 0,
            };
            if !request.valid() {
                return Err(Status::Invalid);
            }
            *out = Box::into_raw(Box::new(FullScan::new(BoundRequest {
                identity: identity.decode()?,
                bounds: request,
            })));
            Ok(())
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_full_scan_free(scan: *mut FullScan) {
        if !scan.is_null() {
            drop(Box::from_raw(scan));
        }
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_full_scan_request(
        scan: *const FullScan,
        data: *mut u8,
        capacity: usize,
        length: *mut usize,
    ) -> u32 {
        status((|| {
            let scan = scan.as_ref().ok_or(Status::Invalid)?;
            if length.is_null() || scan.completion.done {
                return Err(Status::Invalid);
            }
            *length = scan.request.encode(output(data, capacity)?)?;
            Ok(())
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_full_scan_consume(
        scan: *mut FullScan,
        page: Bytes,
        callback: Option<unsafe extern "C" fn(*mut c_void, Bytes, Bytes) -> u32>,
        context: *mut c_void,
        done: *mut u32,
    ) -> u32 {
        status((|| {
            let scan = scan.as_mut().ok_or(Status::Invalid)?;
            let callback = callback.ok_or(Status::Invalid)?;
            if done.is_null() {
                return Err(Status::Invalid);
            }
            *done = u32::from(scan.consume(page.slice()?, |key, value| {
                callback(context, Bytes::from_slice(key), Bytes::from_slice(value)) != 0
            })?);
            Ok(())
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_new(request: Bytes, out: *mut *mut Page) -> u32 {
        status((|| {
            if out.is_null() {
                return Err(Status::Invalid);
            }
            let request = BoundRequest::decode(request.slice()?)?;
            *out = Box::into_raw(Box::new(Page::new(request)?));
            Ok(())
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_free(page: *mut Page) {
        if !page.is_null() {
            drop(Box::from_raw(page));
        }
    }
    #[no_mangle]
    pub extern "C" fn mako_scan_page_visit_limit() -> usize {
        checked::PAGE_ROWS + 1
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_bounds(page: *const Page) -> Bounds {
        let r = &(*page).request.bounds;
        Bounds {
            lo: Bytes::from_slice(&r.lo),
            hi: Bytes::from_slice(r.hi.as_deref().unwrap_or(&[])),
            cursor: Bytes::from_slice(r.cursor.as_deref().unwrap_or(&[])),
            has_hi: u32::from(r.hi.is_some()),
            has_cursor: u32::from(r.cursor.is_some()),
            reverse: u32::from(r.reverse),
        }
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_identity_matches(
        page: *const Page,
        identity: *const Identity,
    ) -> u32 {
        status((|| {
            let page = page.as_ref().ok_or(Status::Invalid)?;
            let identity = identity.as_ref().ok_or(Status::Invalid)?;
            if identity.fixed_coordinate > 1
                || identity.coordinate.len > 64
                || (identity.fixed_coordinate == 0 && identity.coordinate.len != 0)
            {
                return Err(Status::Invalid);
            }
            let matches = page.request.identity.matches(
                identity.transaction,
                identity.grant,
                identity.snapshot_version,
                identity.table,
                identity.fixed_coordinate != 0,
                identity.coordinate.slice()?,
            );
            if matches {
                Ok(())
            } else {
                Err(Status::Invalid)
            }
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_observe_max(page: *mut Page, key: Bytes) -> u32 {
        status((|| {
            let page = page.as_mut().ok_or(Status::Invalid)?;
            if page.error.is_some() || page.budget.count != 0 {
                return Err(Status::Invalid);
            }
            let result = check(page.maximum.observe(&page.request.bounds, key.slice()?));
            if let Err(error) = result {
                page.error = Some(error);
            }
            result
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_maximum(
        page: *const Page,
        maximum: *mut Bytes,
        present: *mut u32,
    ) -> u32 {
        status((|| {
            let page = page.as_ref().ok_or(Status::Invalid)?;
            if maximum.is_null() || present.is_null() {
                return Err(Status::Invalid);
            }
            if let Some(error) = page.error {
                return Err(error);
            }
            *present = u32::from(page.maximum.key.is_some());
            *maximum = Bytes::from_slice(page.maximum.key.as_deref().unwrap_or(&[]));
            Ok(())
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_add(
        page: *mut Page,
        key: Bytes,
        value: Bytes,
        continue_scan: *mut u32,
    ) -> u32 {
        status((|| {
            let page = page.as_mut().ok_or(Status::Invalid)?;
            if continue_scan.is_null() {
                return Err(Status::Invalid);
            }
            *continue_scan = u32::from(page.add(key.slice()?, value.slice()?)?);
            Ok(())
        })())
    }
    #[no_mangle]
    pub unsafe extern "C" fn mako_scan_page_finish(
        page: *const Page,
        data: *mut u8,
        capacity: usize,
        length: *mut usize,
    ) -> u32 {
        status((|| {
            let page = page.as_ref().ok_or(Status::Invalid)?;
            if length.is_null() {
                return Err(Status::Invalid);
            }
            *length = page.finish(output(data, capacity)?)?;
            Ok(())
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(reverse: bool) -> BoundRequest {
        BoundRequest {
            identity: identity(),
            bounds: Request {
                lo: vec![],
                hi: Some(vec![255]),
                cursor: None,
                reverse,
            },
        }
    }
    fn identity() -> ScanIdentity {
        ScanIdentity {
            transaction: crate::types::TxnId {
                client: 7,
                sequence: 9,
            },
            grant: crate::types::Grant {
                owner: 2,
                ownership_version: 11,
            },
            snapshot_version: 17,
            table: 13,
            fixed_coordinate: false,
            coordinate: vec![],
        }
    }
    #[test]
    fn binary_cursor_and_explicit_eof() {
        let mut scan = FullScan::new(request(false));
        let mut page = Page::new(request(false)).ok().unwrap();
        for key in [b"a".as_slice(), b"a\0", b"a\0\0", b"b"] {
            assert!(page.add(key, b"v").ok().unwrap());
        }
        page.budget.more = true;
        let mut bytes = vec![0; PAGE_CAPACITY];
        let n = page.finish(&mut bytes).ok().unwrap();
        let mut keys = Vec::new();
        assert!(!scan
            .consume(&bytes[..n], |k, _| {
                keys.push(k.to_vec());
                true
            })
            .ok()
            .unwrap());
        assert_eq!(
            keys,
            [
                b"a".to_vec(),
                b"a\0".to_vec(),
                b"a\0\0".to_vec(),
                b"b".to_vec()
            ]
        );
        assert!(scan.consume(&bytes[..n], |_, _| true).is_err());
        let empty = Page::new(request(false)).ok().unwrap();
        let n = empty.finish(&mut bytes).ok().unwrap();
        assert!(scan.consume(&bytes[..n], |_, _| true).ok().unwrap());
    }
    #[test]
    fn reverse_boundary_early_stop_and_malformed_page() {
        let mut page = Page::new(request(true)).ok().unwrap();
        for key in [b"z".as_slice(), b"a\0", b"a", b""] {
            assert!(page.add(key, b"v").ok().unwrap());
        }
        let mut bytes = vec![0; PAGE_CAPACITY];
        let n = page.finish(&mut bytes).ok().unwrap();
        let mut scan = FullScan::new(request(true));
        let mut calls = 0;
        assert!(scan
            .consume(&bytes[..n], |_, _| {
                calls += 1;
                false
            })
            .ok()
            .unwrap());
        assert_eq!(calls, 1);
        let mut scan = FullScan::new(request(true));
        assert!(scan
            .consume(&bytes[..n - 1], |_, _| panic!(
                "malformed batch exposed a row"
            ))
            .is_err());
    }
    #[test]
    fn full_size_bounds_and_cursor_fit_with_coordinate_metadata() {
        let mut identity = identity();
        identity.fixed_coordinate = true;
        identity.coordinate = vec![7;64];
        const KEY_BYTES: usize = 1024 * 1024;
        let r = BoundRequest { identity, bounds: Request {
            lo: vec![1;KEY_BYTES+1], hi: Some(vec![3;KEY_BYTES+1]),
            cursor: Some(vec![2;KEY_BYTES]), reverse: false,
        }};
        let mut bytes = vec![0;REQUEST_CAPACITY];
        let n = r.encode(&mut bytes).ok().unwrap();
        assert_eq!(n,84+64+3*KEY_BYTES+2);
        let decoded = BoundRequest::decode(&bytes[..n]).ok().unwrap();
        assert_eq!(decoded.bounds.lo,r.bounds.lo);
        assert_eq!(decoded.bounds.hi,r.bounds.hi);
        assert_eq!(decoded.bounds.cursor,r.bounds.cursor);
        assert_eq!(decoded.identity.coordinate,r.identity.coordinate);
        assert!(r.encode(&mut bytes[..n-1]).is_err());
        assert!(BoundRequest::decode(&vec![0;REQUEST_CAPACITY+1]).is_err());
    }
    #[test]
    fn exact_page_limit_and_request_roundtrip() {
        let mut page = Page::new(request(false)).ok().unwrap();
        for i in 0..PAGE_ROWS {
            assert!(page.add(&[i as u8], b"v").ok().unwrap());
        }
        assert!(!page.add(&[PAGE_ROWS as u8], b"v").ok().unwrap());
        let mut bytes = vec![0; REQUEST_CAPACITY];
        let r = BoundRequest {
            identity: identity(),
            bounds: Request {
                lo: b"a\0".to_vec(),
                hi: Some(b"z".to_vec()),
                cursor: Some(b"b\0".to_vec()),
                reverse: true,
            },
        };
        let n = r.encode(&mut bytes).ok().unwrap();
        let decoded = BoundRequest::decode(&bytes[..n]).ok().unwrap();
        assert_eq!(decoded.bounds.lo, r.bounds.lo);
        assert_eq!(decoded.bounds.hi, r.bounds.hi);
        assert_eq!(decoded.bounds.cursor, r.bounds.cursor);
        assert!(decoded.bounds.reverse);
        assert!(decoded.identity.transaction == r.identity.transaction);
        assert!(decoded.identity.grant == r.identity.grant);
        assert_eq!(decoded.identity.table, r.identity.table);
        assert_eq!(decoded.identity.coordinate, r.identity.coordinate);
        assert!(BoundRequest::decode(&bytes[..n + 1]).is_err());
    }
    #[test]
    fn oversized_and_out_of_range_rows_are_errors_not_eof() {
        let mut page = Page::new(request(false)).ok().unwrap();
        assert!(page.add(b"a", &vec![0; PAGE_CAPACITY]).is_err());
        let mut bytes = vec![0; PAGE_CAPACITY];
        assert!(page.finish(&mut bytes).is_err());
        let mut page = Page::new(request(false)).ok().unwrap();
        assert!(page.add(&[255], b"outside exclusive bound").is_err());
        assert!(page.finish(&mut bytes).is_err());
        let mut page = Page::new(request(false)).ok().unwrap();
        assert!(page.add(b"a", b"v").ok().unwrap());
        assert!(page.add(b"a", b"duplicate").is_err());
    }
    #[test]
    fn reverse_pages_resume_strictly_below_exact_binary_cursor() {
        let mut scan = FullScan::new(request(true));
        let mut first = Page::new(request(true)).ok().unwrap();
        assert!(first.add(b"a\0", b"one").ok().unwrap());
        first.budget.more = true;
        let mut bytes = vec![0; PAGE_CAPACITY];
        let n = first.finish(&mut bytes).ok().unwrap();
        assert!(!scan.consume(&bytes[..n], |_, _| true).ok().unwrap());
        let mut encoded = vec![0; REQUEST_CAPACITY];
        let n = scan.request.encode(&mut encoded).ok().unwrap();
        let next = BoundRequest::decode(&encoded[..n]).ok().unwrap();
        assert_eq!(next.bounds.cursor.as_deref(), Some(b"a\0".as_slice()));
        let mut second = Page::new(next).ok().unwrap();
        assert!(second.add(b"a", b"two").ok().unwrap());
        assert!(second.add(b"", b"three").ok().unwrap());
        let n = second.finish(&mut bytes).ok().unwrap();
        let mut keys = Vec::new();
        assert!(scan
            .consume(&bytes[..n], |key, _| {
                keys.push(key.to_vec());
                true
            })
            .ok()
            .unwrap());
        assert_eq!(keys, [b"a".to_vec(), Vec::new()]);
    }
    #[test]
    fn unbounded_reverse_discovers_real_maximum_and_preserves_empty_key() {
        let unbounded = || BoundRequest {
            identity: identity(),
            bounds: Request {
                lo: vec![],
                hi: None,
                cursor: None,
                reverse: true,
            },
        };
        let mut scan = FullScan::new(unbounded());
        let mut encoded = vec![0; REQUEST_CAPACITY];
        let n = scan.request.encode(&mut encoded).ok().unwrap();
        let mut page = Page::new(BoundRequest::decode(&encoded[..n]).ok().unwrap())
            .ok()
            .unwrap();
        assert!(page.maximum.key.is_none());
        let keys = [vec![], vec![0], vec![255], vec![255, 0, 255]];
        for key in &keys {
            assert_eq!(page.maximum.observe(&page.request.bounds, key), Status::Ok);
        }
        assert_eq!(page.maximum.key.as_ref(), keys.last());
        for key in keys.iter().rev() {
            assert!(page.add(key, b"").ok().unwrap());
        }
        let mut bytes = vec![0; PAGE_CAPACITY];
        let n = page.finish(&mut bytes).ok().unwrap();
        let mut delivered = Vec::new();
        assert!(scan
            .consume(&bytes[..n], |key, value| {
                assert!(value.is_empty());
                delivered.push(key.to_vec());
                true
            })
            .ok()
            .unwrap());
        assert_eq!(delivered, keys.into_iter().rev().collect::<Vec<_>>());
        assert_eq!(scan.request.bounds.cursor.as_deref(), Some(b"".as_slice()));
        assert!(scan
            .consume(&bytes[..n], |_, _| panic!("completed scan replay"))
            .is_err());
        let mut only_empty = Maximum::new();
        assert_eq!(only_empty.observe(&unbounded().bounds, b""), Status::Ok);
        assert_eq!(only_empty.key.as_deref(), Some(b"".as_slice()));
    }
    #[test]
    fn byte_full_page_and_callback_stop_are_terminal_without_replay() {
        let unbounded = || BoundRequest {
            identity: identity(),
            bounds: Request {
                lo: vec![],
                hi: None,
                cursor: None,
                reverse: false,
            },
        };
        let mut page = Page::new(unbounded()).ok().unwrap();
        assert!(page.add(b"", &vec![0; PAGE_CAPACITY - 36]).ok().unwrap());
        assert!(!page.add(b"a", b"").ok().unwrap());
        let mut bytes = vec![0; PAGE_CAPACITY];
        let n = page.finish(&mut bytes).ok().unwrap();
        assert_eq!(n, PAGE_CAPACITY);
        let mut scan = FullScan::new(unbounded());
        assert!(scan.consume(&bytes[..n], |_, _| false).ok().unwrap());
        assert!(scan
            .consume(&bytes[..n], |_, _| panic!("stopped scan replay"))
            .is_err());
        let mut empty = FullScan::new(unbounded());
        let n = Page::new(unbounded())
            .ok()
            .unwrap()
            .finish(&mut bytes)
            .ok()
            .unwrap();
        assert!(empty
            .consume(&bytes[..n], |_, _| panic!("empty page delivered"))
            .ok()
            .unwrap());
    }
    #[test]
    fn identity_roundtrip_distinguishes_fixed_empty_and_rejects_relabeling() {
        let mut r = request(false);
        r.identity.fixed_coordinate = true;
        r.identity.coordinate = vec![0, 255, 0];
        let mut bytes = vec![0; REQUEST_CAPACITY];
        let n = r.encode(&mut bytes).ok().unwrap();
        let decoded = BoundRequest::decode(&bytes[..n]).ok().unwrap();
        assert!(decoded.identity.matches(
            r.identity.transaction,
            r.identity.grant,
            r.identity.snapshot_version,
            r.identity.table,
            true,
            &[0, 255, 0]
        ));
        assert!(!decoded.identity.matches(
            r.identity.transaction,
            r.identity.grant,
            r.identity.snapshot_version,
            r.identity.table + 1,
            true,
            &[0, 255, 0]
        ));
        assert!(!decoded.identity.matches(
            r.identity.transaction,
            crate::types::Grant {
                ownership_version: r.identity.grant.ownership_version + 1,
                ..r.identity.grant
            },
            r.identity.snapshot_version,
            r.identity.table,
            true,
            &[0, 255, 0]
        ));
        assert!(!decoded.identity.matches(
            r.identity.transaction,
            r.identity.grant,
            r.identity.snapshot_version + 1,
            r.identity.table,
            true,
            &[0, 255, 0]
        ));
        r.identity.coordinate.clear();
        let n = r.encode(&mut bytes).ok().unwrap();
        let decoded = BoundRequest::decode(&bytes[..n]).ok().unwrap();
        assert!(decoded.identity.fixed_coordinate);
        assert!(!decoded.identity.matches(
            r.identity.transaction,
            r.identity.grant,
            r.identity.snapshot_version,
            r.identity.table,
            false,
            &[]
        ));
    }
    #[test]
    fn raw_identity_does_not_bound_raw_keys_to_coordinate_capacity() {
        let mut r = request(false);
        r.bounds.lo = vec![0; 128];
        r.bounds.hi = None;
        let mut bytes = vec![0; REQUEST_CAPACITY];
        let n = r.encode(&mut bytes).ok().unwrap();
        let decoded = BoundRequest::decode(&bytes[..n]).ok().unwrap();
        assert_eq!(decoded.bounds.lo, r.bounds.lo);
        assert!(!decoded.identity.fixed_coordinate);
        assert!(decoded.identity.coordinate.is_empty());
    }
    #[test]
    fn wrong_snapshot_page_is_rejected_before_callbacks() {
        let mut wrong = request(false);
        wrong.identity.snapshot_version += 1;
        let mut page = Page::new(wrong).ok().unwrap();
        assert!(page.add(b"k", b"v").ok().unwrap());
        let mut bytes = vec![0; PAGE_CAPACITY];
        let n = page.finish(&mut bytes).ok().unwrap();
        let mut scan = FullScan::new(request(false));
        assert!(scan
            .consume(&bytes[..n], |_, _| panic!(
                "wrong snapshot reached callback"
            ))
            .is_err());
        assert_eq!(scan.request.identity.snapshot_version, 17);
        assert!(scan.request.bounds.cursor.is_none());
        assert!(!scan.completion.done);
        let mut correct = Page::new(request(false)).ok().unwrap();
        assert!(correct.add(b"k", b"v").ok().unwrap());
        let n = correct.finish(&mut bytes).ok().unwrap();
        let mut count = 0;
        assert!(scan
            .consume(&bytes[..n], |_, _| {
                count += 1;
                true
            })
            .ok()
            .unwrap());
        assert_eq!(count, 1);
    }
}
