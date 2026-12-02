/* Recorded with SQLite 3.50.4; each row checks prepare, step and all returned values. */
static const Step reopen_0[] = {
    {"determinism.reopen.app_det.stored.missing.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.stored.missing.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.stored.missing.2", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.reopen.app_det.stored.missing.3", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.reopen.app_det.stored.missing.4", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step reopen_1[] = {
    {"determinism.reopen.app_det.stored.plain.0", "SELECT count(*) FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.stored.plain.1", "SELECT x FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.stored.plain.2", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.stored.plain.3", "INSERT INTO det_t(x) VALUES(2)", 11, 11, "[]"},
    {"determinism.reopen.app_det.stored.plain.4", "SELECT * FROM det_t", 11, 11, "[]"},
};
static const Step reopen_2[] = {
    {"determinism.reopen.app_det.stored.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.stored.deterministic.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.stored.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.reopen.app_det.stored.deterministic.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.stored.deterministic.4", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
};
static const Step reopen_4[] = {
    {"determinism.reopen.app_det.virtual.missing.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.virtual.missing.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.virtual.missing.2", "SELECT * FROM det_t", 1, 1, "[]"},
    {"determinism.reopen.app_det.virtual.missing.3", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.reopen.app_det.virtual.missing.4", "SELECT * FROM det_t", 1, 1, "[]"},
};
static const Step reopen_5[] = {
    {"determinism.reopen.app_det.virtual.plain.0", "SELECT count(*) FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.virtual.plain.1", "SELECT x FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.virtual.plain.2", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.virtual.plain.3", "INSERT INTO det_t(x) VALUES(2)", 11, 11, "[]"},
    {"determinism.reopen.app_det.virtual.plain.4", "SELECT * FROM det_t", 11, 11, "[]"},
};
static const Step reopen_6[] = {
    {"determinism.reopen.app_det.virtual.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.virtual.deterministic.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.virtual.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.reopen.app_det.virtual.deterministic.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.virtual.deterministic.4", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
};
static const Step reopen_8[] = {
    {"determinism.reopen.app_det.index.missing.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.index.missing.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.index.missing.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.index.missing.3", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.reopen.app_det.index.missing.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step reopen_9[] = {
    {"determinism.reopen.app_det.index.plain.0", "SELECT count(*) FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.index.plain.1", "SELECT x FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.index.plain.2", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.index.plain.3", "INSERT INTO det_t(x) VALUES(2)", 11, 11, "[]"},
    {"determinism.reopen.app_det.index.plain.4", "SELECT * FROM det_t", 11, 11, "[]"},
};
static const Step reopen_10[] = {
    {"determinism.reopen.app_det.index.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.index.deterministic.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.index.deterministic.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.index.deterministic.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
};
static const Step reopen_12[] = {
    {"determinism.reopen.app_det.partial.missing.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.partial.missing.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.partial.missing.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.partial.missing.3", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.reopen.app_det.partial.missing.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step reopen_13[] = {
    {"determinism.reopen.app_det.partial.plain.0", "SELECT count(*) FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.partial.plain.1", "SELECT x FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.partial.plain.2", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.reopen.app_det.partial.plain.3", "INSERT INTO det_t(x) VALUES(2)", 11, 11, "[]"},
    {"determinism.reopen.app_det.partial.plain.4", "SELECT * FROM det_t", 11, 11, "[]"},
};
static const Step reopen_14[] = {
    {"determinism.reopen.app_det.partial.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.partial.deterministic.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.partial.deterministic.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.partial.deterministic.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
};
static const Step reopen_16[] = {
    {"determinism.reopen.app_det.check.missing.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.missing.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.missing.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.missing.3", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.reopen.app_det.check.missing.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step reopen_17[] = {
    {"determinism.reopen.app_det.check.plain.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.plain.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.plain.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.check.plain.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
};
static const Step reopen_18[] = {
    {"determinism.reopen.app_det.check.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.deterministic.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.check.deterministic.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.check.deterministic.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
};
static const Step reopen_20[] = {
    {"determinism.reopen.app_det.default.missing.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.missing.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.missing.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.missing.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.default.missing.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
};
static const Step reopen_21[] = {
    {"determinism.reopen.app_det.default.plain.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.plain.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.plain.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.default.plain.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
};
static const Step reopen_22[] = {
    {"determinism.reopen.app_det.default.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.deterministic.1", "SELECT x FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.reopen.app_det.default.deterministic.3", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.reopen.app_det.default.deterministic.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
};
static const Scenario reopen_scenarios[] = {
    {"app_det", 1, -1, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", reopen_0, 5, 5},
    {"app_det", 1, 0, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", reopen_1, 5, 5},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", reopen_2, 5, 5},
    {"app_det", 1, -1, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", reopen_4, 5, 5},
    {"app_det", 1, 0, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", reopen_5, 5, 5},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", reopen_6, 5, 5},
    {"app_det", 1, -1, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(app_det(x))", reopen_8, 5, 5},
    {"app_det", 1, 0, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(app_det(x))", reopen_9, 5, 5},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(app_det(x))", reopen_10, 5, 5},
    {"app_det", 1, -1, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(x) WHERE app_det(x)>0", reopen_12, 5, 5},
    {"app_det", 1, 0, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(x) WHERE app_det(x)>0", reopen_13, 5, 5},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(x) WHERE app_det(x)>0", reopen_14, 5, 5},
    {"app_det", 1, -1, "CREATE TABLE det_t(x CHECK(app_det(x)>0))", reopen_16, 5, 5},
    {"app_det", 1, 0, "CREATE TABLE det_t(x CHECK(app_det(x)>0))", reopen_17, 5, 5},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x CHECK(app_det(x)>0))", reopen_18, 5, 5},
    {"app_det", 1, -1, "CREATE TABLE det_t(x DEFAULT(app_det(1)))", reopen_20, 5, 5},
    {"app_det", 1, 0, "CREATE TABLE det_t(x DEFAULT(app_det(1)))", reopen_21, 5, 5},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x DEFAULT(app_det(1)))", reopen_22, 5, 5},
};
static const Step cached_0[] = {
    {"determinism.cached.app_det.stored.plain.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.stored.plain.1", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.cached.app_det.stored.plain.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.stored.plain.3", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
    {"determinism.cached.app_det.stored.plain.4", "SELECT count(*) FROM det_t", 0, 11, "[]"},
    {"determinism.cached.app_det.stored.plain.5", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.cached.app_det.stored.plain.6", "INSERT INTO det_t(x) VALUES(3)", 11, 11, "[]"},
};
static const Step cached_1[] = {
    {"determinism.cached.app_det.stored.deleted.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.stored.deleted.1", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.cached.app_det.stored.deleted.2", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.cached.app_det.stored.deleted.3", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.cached.app_det.stored.deleted.4", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.stored.deleted.5", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.cached.app_det.stored.deleted.6", "INSERT INTO det_t(x) VALUES(3)", 1, 1, "[]"},
};
static const Step cached_2[] = {
    {"determinism.cached.app_det.stored.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.stored.deterministic.1", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.cached.app_det.stored.deterministic.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.stored.deterministic.3", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
    {"determinism.cached.app_det.stored.deterministic.4", "SELECT count(*) FROM det_t", 0, 101, "[[\"2\"]]"},
    {"determinism.cached.app_det.stored.deterministic.5", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
    {"determinism.cached.app_det.stored.deterministic.6", "INSERT INTO det_t(x) VALUES(3)", 0, 101, "[]"},
};
static const Step cached_3[] = {
    {"determinism.cached.app_det.virtual.plain.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.virtual.plain.1", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.cached.app_det.virtual.plain.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.virtual.plain.3", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
    {"determinism.cached.app_det.virtual.plain.4", "SELECT count(*) FROM det_t", 0, 11, "[]"},
    {"determinism.cached.app_det.virtual.plain.5", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.cached.app_det.virtual.plain.6", "INSERT INTO det_t(x) VALUES(3)", 11, 11, "[]"},
};
static const Step cached_4[] = {
    {"determinism.cached.app_det.virtual.deleted.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.virtual.deleted.1", "SELECT * FROM det_t", 1, 1, "[]"},
    {"determinism.cached.app_det.virtual.deleted.2", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.cached.app_det.virtual.deleted.3", "SELECT * FROM det_t", 1, 1, "[]"},
    {"determinism.cached.app_det.virtual.deleted.4", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.virtual.deleted.5", "SELECT * FROM det_t", 1, 1, "[]"},
    {"determinism.cached.app_det.virtual.deleted.6", "INSERT INTO det_t(x) VALUES(3)", 1, 1, "[]"},
};
static const Step cached_5[] = {
    {"determinism.cached.app_det.virtual.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.virtual.deterministic.1", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"]]"},
    {"determinism.cached.app_det.virtual.deterministic.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.virtual.deterministic.3", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
    {"determinism.cached.app_det.virtual.deterministic.4", "SELECT count(*) FROM det_t", 0, 101, "[[\"2\"]]"},
    {"determinism.cached.app_det.virtual.deterministic.5", "SELECT * FROM det_t", 0, 101, "[[\"1\",\"11\"],[\"2\",\"12\"]]"},
    {"determinism.cached.app_det.virtual.deterministic.6", "INSERT INTO det_t(x) VALUES(3)", 0, 101, "[]"},
};
static const Step cached_6[] = {
    {"determinism.cached.app_det.index.plain.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.plain.1", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.plain.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.index.plain.3", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
    {"determinism.cached.app_det.index.plain.4", "REINDEX det_i", 0, 101, "[]"},
    {"determinism.cached.app_det.index.plain.5", "SELECT count(*) FROM det_t", 0, 11, "[]"},
    {"determinism.cached.app_det.index.plain.6", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.cached.app_det.index.plain.7", "INSERT INTO det_t(x) VALUES(3)", 11, 11, "[]"},
};
static const Step cached_7[] = {
    {"determinism.cached.app_det.index.deleted.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.deleted.1", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.deleted.2", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.cached.app_det.index.deleted.3", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.deleted.4", "REINDEX det_i", 1, 1, "[]"},
    {"determinism.cached.app_det.index.deleted.5", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.deleted.6", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.deleted.7", "INSERT INTO det_t(x) VALUES(3)", 1, 1, "[]"},
};
static const Step cached_8[] = {
    {"determinism.cached.app_det.index.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.deterministic.1", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.index.deterministic.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.index.deterministic.3", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
    {"determinism.cached.app_det.index.deterministic.4", "REINDEX det_i", 0, 101, "[]"},
    {"determinism.cached.app_det.index.deterministic.5", "SELECT count(*) FROM det_t", 0, 101, "[[\"2\"]]"},
    {"determinism.cached.app_det.index.deterministic.6", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
    {"determinism.cached.app_det.index.deterministic.7", "INSERT INTO det_t(x) VALUES(3)", 0, 101, "[]"},
};
static const Step cached_9[] = {
    {"determinism.cached.app_det.partial.plain.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.plain.1", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.plain.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.partial.plain.3", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
    {"determinism.cached.app_det.partial.plain.4", "REINDEX det_i", 0, 101, "[]"},
    {"determinism.cached.app_det.partial.plain.5", "SELECT count(*) FROM det_t", 0, 11, "[]"},
    {"determinism.cached.app_det.partial.plain.6", "SELECT * FROM det_t", 11, 11, "[]"},
    {"determinism.cached.app_det.partial.plain.7", "INSERT INTO det_t(x) VALUES(3)", 11, 11, "[]"},
};
static const Step cached_10[] = {
    {"determinism.cached.app_det.partial.deleted.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.deleted.1", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.deleted.2", "INSERT INTO det_t(x) VALUES(2)", 1, 1, "[]"},
    {"determinism.cached.app_det.partial.deleted.3", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.deleted.4", "REINDEX det_i", 1, 1, "[]"},
    {"determinism.cached.app_det.partial.deleted.5", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.deleted.6", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.deleted.7", "INSERT INTO det_t(x) VALUES(3)", 1, 1, "[]"},
};
static const Step cached_11[] = {
    {"determinism.cached.app_det.partial.deterministic.0", "SELECT count(*) FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.deterministic.1", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
    {"determinism.cached.app_det.partial.deterministic.2", "INSERT INTO det_t(x) VALUES(2)", 0, 101, "[]"},
    {"determinism.cached.app_det.partial.deterministic.3", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
    {"determinism.cached.app_det.partial.deterministic.4", "REINDEX det_i", 0, 101, "[]"},
    {"determinism.cached.app_det.partial.deterministic.5", "SELECT count(*) FROM det_t", 0, 101, "[[\"2\"]]"},
    {"determinism.cached.app_det.partial.deterministic.6", "SELECT * FROM det_t", 0, 101, "[[\"1\"],[\"2\"]]"},
    {"determinism.cached.app_det.partial.deterministic.7", "INSERT INTO det_t(x) VALUES(3)", 0, 101, "[]"},
};
static const Scenario cached_scenarios[] = {
    {"app_det", 1, 0, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", cached_0, 4, 7},
    {"app_det", 1, -1, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", cached_1, 4, 7},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", cached_2, 4, 7},
    {"app_det", 1, 0, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", cached_3, 4, 7},
    {"app_det", 1, -1, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", cached_4, 4, 7},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", cached_5, 4, 7},
    {"app_det", 1, 0, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(app_det(x))", cached_6, 5, 8},
    {"app_det", 1, -1, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(app_det(x))", cached_7, 5, 8},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(app_det(x))", cached_8, 5, 8},
    {"app_det", 1, 0, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(x) WHERE app_det(x)>0", cached_9, 5, 8},
    {"app_det", 1, -1, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(x) WHERE app_det(x)>0", cached_10, 5, 8},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x);CREATE INDEX det_i ON det_t(x) WHERE app_det(x)>0", cached_11, 5, 8},
};
static const Step ddl_0[] = {
    {"determinism.ddl.app_det.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", 1, 1, "[]"},
    {"determinism.ddl.app_det.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.app_det.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_1[] = {
    {"determinism.ddl.app_det.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.app_det.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.app_det.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_2[] = {
    {"determinism.ddl.app_det.index.plain.0", "CREATE INDEX det_fi ON det_t(app_det(x))", 1, 1, "[]"},
    {"determinism.ddl.app_det.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.app_det.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_3[] = {
    {"determinism.ddl.app_det.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (app_det(x))>0", 1, 1, "[]"},
    {"determinism.ddl.app_det.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.app_det.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_4[] = {
    {"determinism.ddl.app_det.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (app_det(x)) STORED)", 0, 101, "[]"},
    {"determinism.ddl.app_det.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.app_det.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_5[] = {
    {"determinism.ddl.app_det.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (app_det(x)) VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.app_det.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.app_det.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_6[] = {
    {"determinism.ddl.app_det.index.deterministic.0", "CREATE INDEX det_fi ON det_t(app_det(x))", 0, 101, "[]"},
    {"determinism.ddl.app_det.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.app_det.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_7[] = {
    {"determinism.ddl.app_det.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (app_det(x))>0", 0, 101, "[]"},
    {"determinism.ddl.app_det.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.app_det.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_8[] = {
    {"determinism.ddl.abs.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (abs(x)) STORED)", 1, 1, "[]"},
    {"determinism.ddl.abs.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.abs.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_9[] = {
    {"determinism.ddl.abs.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (abs(x)) VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.abs.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.abs.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_10[] = {
    {"determinism.ddl.abs.index.plain.0", "CREATE INDEX det_fi ON det_t(abs(x))", 1, 1, "[]"},
    {"determinism.ddl.abs.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.abs.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_11[] = {
    {"determinism.ddl.abs.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (abs(x))>0", 1, 1, "[]"},
    {"determinism.ddl.abs.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.abs.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_12[] = {
    {"determinism.ddl.abs.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (abs(x)) STORED)", 0, 101, "[]"},
    {"determinism.ddl.abs.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.abs.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_13[] = {
    {"determinism.ddl.abs.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (abs(x)) VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.abs.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.abs.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_14[] = {
    {"determinism.ddl.abs.index.deterministic.0", "CREATE INDEX det_fi ON det_t(abs(x))", 0, 101, "[]"},
    {"determinism.ddl.abs.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.abs.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_15[] = {
    {"determinism.ddl.abs.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (abs(x))>0", 0, 101, "[]"},
    {"determinism.ddl.abs.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.abs.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_16[] = {
    {"determinism.ddl.random.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (random()) STORED)", 1, 1, "[]"},
    {"determinism.ddl.random.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.random.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_17[] = {
    {"determinism.ddl.random.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (random()) VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.random.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.random.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_18[] = {
    {"determinism.ddl.random.index.plain.0", "CREATE INDEX det_fi ON det_t(random())", 1, 1, "[]"},
    {"determinism.ddl.random.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.random.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_19[] = {
    {"determinism.ddl.random.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (random())>0", 1, 1, "[]"},
    {"determinism.ddl.random.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.random.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_20[] = {
    {"determinism.ddl.random.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (random()) STORED)", 0, 101, "[]"},
    {"determinism.ddl.random.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.random.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_21[] = {
    {"determinism.ddl.random.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (random()) VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.random.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.random.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_22[] = {
    {"determinism.ddl.random.index.deterministic.0", "CREATE INDEX det_fi ON det_t(random())", 0, 101, "[]"},
    {"determinism.ddl.random.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.random.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_23[] = {
    {"determinism.ddl.random.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (random())>0", 0, 101, "[]"},
    {"determinism.ddl.random.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.random.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_24[] = {
    {"determinism.ddl.current_timestamp.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (CURRENT_TIMESTAMP) STORED)", 1, 1, "[]"},
    {"determinism.ddl.current_timestamp.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.current_timestamp.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_25[] = {
    {"determinism.ddl.current_timestamp.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (CURRENT_TIMESTAMP) VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.current_timestamp.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.current_timestamp.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_26[] = {
    {"determinism.ddl.current_timestamp.index.plain.0", "CREATE INDEX det_fi ON det_t(CURRENT_TIMESTAMP)", 1, 1, "[]"},
    {"determinism.ddl.current_timestamp.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_27[] = {
    {"determinism.ddl.current_timestamp.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (CURRENT_TIMESTAMP)>0", 1, 1, "[]"},
    {"determinism.ddl.current_timestamp.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_28[] = {
    {"determinism.ddl.current_timestamp.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (CURRENT_TIMESTAMP) STORED)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_29[] = {
    {"determinism.ddl.current_timestamp.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (CURRENT_TIMESTAMP) VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_30[] = {
    {"determinism.ddl.current_timestamp.index.deterministic.0", "CREATE INDEX det_fi ON det_t(CURRENT_TIMESTAMP)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_31[] = {
    {"determinism.ddl.current_timestamp.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (CURRENT_TIMESTAMP)>0", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.current_timestamp.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_32[] = {
    {"determinism.ddl.count.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (count(*)) STORED)", 1, 1, "[]"},
    {"determinism.ddl.count.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.count.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_33[] = {
    {"determinism.ddl.count.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (count(*)) VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.count.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.count.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_34[] = {
    {"determinism.ddl.count.index.plain.0", "CREATE INDEX det_fi ON det_t(count(*))", 1, 1, "[]"},
    {"determinism.ddl.count.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.count.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_35[] = {
    {"determinism.ddl.count.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (count(*))>0", 1, 1, "[]"},
    {"determinism.ddl.count.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.count.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_36[] = {
    {"determinism.ddl.count.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (count(*)) STORED)", 0, 101, "[]"},
    {"determinism.ddl.count.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.count.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_37[] = {
    {"determinism.ddl.count.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (count(*)) VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.count.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.count.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_38[] = {
    {"determinism.ddl.count.index.deterministic.0", "CREATE INDEX det_fi ON det_t(count(*))", 0, 101, "[]"},
    {"determinism.ddl.count.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.count.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_39[] = {
    {"determinism.ddl.count.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (count(*))>0", 0, 101, "[]"},
    {"determinism.ddl.count.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.count.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_40[] = {
    {"determinism.ddl.row_number.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (row_number()) STORED)", 1, 1, "[]"},
    {"determinism.ddl.row_number.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.row_number.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_41[] = {
    {"determinism.ddl.row_number.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (row_number()) VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.row_number.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.row_number.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_42[] = {
    {"determinism.ddl.row_number.index.plain.0", "CREATE INDEX det_fi ON det_t(row_number())", 1, 1, "[]"},
    {"determinism.ddl.row_number.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.row_number.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_43[] = {
    {"determinism.ddl.row_number.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (row_number())>0", 1, 1, "[]"},
    {"determinism.ddl.row_number.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.row_number.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_44[] = {
    {"determinism.ddl.row_number.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (row_number()) STORED)", 0, 101, "[]"},
    {"determinism.ddl.row_number.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.row_number.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_45[] = {
    {"determinism.ddl.row_number.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (row_number()) VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.row_number.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.row_number.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_46[] = {
    {"determinism.ddl.row_number.index.deterministic.0", "CREATE INDEX det_fi ON det_t(row_number())", 0, 101, "[]"},
    {"determinism.ddl.row_number.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.row_number.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_47[] = {
    {"determinism.ddl.row_number.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (row_number())>0", 0, 101, "[]"},
    {"determinism.ddl.row_number.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.row_number.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_48[] = {
    {"determinism.ddl.like.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x LIKE '1%') STORED)", 1, 1, "[]"},
    {"determinism.ddl.like.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.like.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_49[] = {
    {"determinism.ddl.like.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x LIKE '1%') VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.like.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.like.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_50[] = {
    {"determinism.ddl.like.index.plain.0", "CREATE INDEX det_fi ON det_t(x LIKE '1%')", 1, 1, "[]"},
    {"determinism.ddl.like.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.like.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_51[] = {
    {"determinism.ddl.like.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (x LIKE '1%')>0", 1, 1, "[]"},
    {"determinism.ddl.like.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.like.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_52[] = {
    {"determinism.ddl.like.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x LIKE '1%') STORED)", 0, 101, "[]"},
    {"determinism.ddl.like.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.like.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_53[] = {
    {"determinism.ddl.like.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x LIKE '1%') VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.like.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.like.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_54[] = {
    {"determinism.ddl.like.index.deterministic.0", "CREATE INDEX det_fi ON det_t(x LIKE '1%')", 0, 101, "[]"},
    {"determinism.ddl.like.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.like.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_55[] = {
    {"determinism.ddl.like.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (x LIKE '1%')>0", 0, 101, "[]"},
    {"determinism.ddl.like.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.like.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_56[] = {
    {"determinism.ddl.glob.stored.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x GLOB '1*') STORED)", 1, 1, "[]"},
    {"determinism.ddl.glob.stored.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.glob.stored.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_57[] = {
    {"determinism.ddl.glob.virtual.plain.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x GLOB '1*') VIRTUAL)", 1, 1, "[]"},
    {"determinism.ddl.glob.virtual.plain.1", "INSERT INTO det_g(x) VALUES(1)", 1, 1, "[]"},
    {"determinism.ddl.glob.virtual.plain.2", "SELECT * FROM det_g", 1, 1, "[]"},
};
static const Step ddl_58[] = {
    {"determinism.ddl.glob.index.plain.0", "CREATE INDEX det_fi ON det_t(x GLOB '1*')", 1, 1, "[]"},
    {"determinism.ddl.glob.index.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.glob.index.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_59[] = {
    {"determinism.ddl.glob.partial.plain.0", "CREATE INDEX det_pi ON det_t(x) WHERE (x GLOB '1*')>0", 1, 1, "[]"},
    {"determinism.ddl.glob.partial.plain.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.glob.partial.plain.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_60[] = {
    {"determinism.ddl.glob.stored.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x GLOB '1*') STORED)", 0, 101, "[]"},
    {"determinism.ddl.glob.stored.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.glob.stored.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_61[] = {
    {"determinism.ddl.glob.virtual.deterministic.0", "CREATE TABLE det_g(x,y GENERATED ALWAYS AS (x GLOB '1*') VIRTUAL)", 0, 101, "[]"},
    {"determinism.ddl.glob.virtual.deterministic.1", "INSERT INTO det_g(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.glob.virtual.deterministic.2", "SELECT * FROM det_g", 0, 101, "[[\"1\",\"11\"]]"},
};
static const Step ddl_62[] = {
    {"determinism.ddl.glob.index.deterministic.0", "CREATE INDEX det_fi ON det_t(x GLOB '1*')", 0, 101, "[]"},
    {"determinism.ddl.glob.index.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.glob.index.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Step ddl_63[] = {
    {"determinism.ddl.glob.partial.deterministic.0", "CREATE INDEX det_pi ON det_t(x) WHERE (x GLOB '1*')>0", 0, 101, "[]"},
    {"determinism.ddl.glob.partial.deterministic.1", "INSERT INTO det_t(x) VALUES(1)", 0, 101, "[]"},
    {"determinism.ddl.glob.partial.deterministic.2", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
};
static const Scenario ddl_scenarios[] = {
    {"app_det", 1, 0, "CREATE TABLE det_t(x)", ddl_0, 3, 3},
    {"app_det", 1, 0, "CREATE TABLE det_t(x)", ddl_1, 3, 3},
    {"app_det", 1, 0, "CREATE TABLE det_t(x)", ddl_2, 3, 3},
    {"app_det", 1, 0, "CREATE TABLE det_t(x)", ddl_3, 3, 3},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x)", ddl_4, 3, 3},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x)", ddl_5, 3, 3},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x)", ddl_6, 3, 3},
    {"app_det", 1, 2048, "CREATE TABLE det_t(x)", ddl_7, 3, 3},
    {"abs", 1, 0, "CREATE TABLE det_t(x)", ddl_8, 3, 3},
    {"abs", 1, 0, "CREATE TABLE det_t(x)", ddl_9, 3, 3},
    {"abs", 1, 0, "CREATE TABLE det_t(x)", ddl_10, 3, 3},
    {"abs", 1, 0, "CREATE TABLE det_t(x)", ddl_11, 3, 3},
    {"abs", 1, 2048, "CREATE TABLE det_t(x)", ddl_12, 3, 3},
    {"abs", 1, 2048, "CREATE TABLE det_t(x)", ddl_13, 3, 3},
    {"abs", 1, 2048, "CREATE TABLE det_t(x)", ddl_14, 3, 3},
    {"abs", 1, 2048, "CREATE TABLE det_t(x)", ddl_15, 3, 3},
    {"random", 0, 0, "CREATE TABLE det_t(x)", ddl_16, 3, 3},
    {"random", 0, 0, "CREATE TABLE det_t(x)", ddl_17, 3, 3},
    {"random", 0, 0, "CREATE TABLE det_t(x)", ddl_18, 3, 3},
    {"random", 0, 0, "CREATE TABLE det_t(x)", ddl_19, 3, 3},
    {"random", 0, 2048, "CREATE TABLE det_t(x)", ddl_20, 3, 3},
    {"random", 0, 2048, "CREATE TABLE det_t(x)", ddl_21, 3, 3},
    {"random", 0, 2048, "CREATE TABLE det_t(x)", ddl_22, 3, 3},
    {"random", 0, 2048, "CREATE TABLE det_t(x)", ddl_23, 3, 3},
    {"current_timestamp", 0, 0, "CREATE TABLE det_t(x)", ddl_24, 3, 3},
    {"current_timestamp", 0, 0, "CREATE TABLE det_t(x)", ddl_25, 3, 3},
    {"current_timestamp", 0, 0, "CREATE TABLE det_t(x)", ddl_26, 3, 3},
    {"current_timestamp", 0, 0, "CREATE TABLE det_t(x)", ddl_27, 3, 3},
    {"current_timestamp", 0, 2048, "CREATE TABLE det_t(x)", ddl_28, 3, 3},
    {"current_timestamp", 0, 2048, "CREATE TABLE det_t(x)", ddl_29, 3, 3},
    {"current_timestamp", 0, 2048, "CREATE TABLE det_t(x)", ddl_30, 3, 3},
    {"current_timestamp", 0, 2048, "CREATE TABLE det_t(x)", ddl_31, 3, 3},
    {"count", 0, 0, "CREATE TABLE det_t(x)", ddl_32, 3, 3},
    {"count", 0, 0, "CREATE TABLE det_t(x)", ddl_33, 3, 3},
    {"count", 0, 0, "CREATE TABLE det_t(x)", ddl_34, 3, 3},
    {"count", 0, 0, "CREATE TABLE det_t(x)", ddl_35, 3, 3},
    {"count", 0, 2048, "CREATE TABLE det_t(x)", ddl_36, 3, 3},
    {"count", 0, 2048, "CREATE TABLE det_t(x)", ddl_37, 3, 3},
    {"count", 0, 2048, "CREATE TABLE det_t(x)", ddl_38, 3, 3},
    {"count", 0, 2048, "CREATE TABLE det_t(x)", ddl_39, 3, 3},
    {"row_number", 0, 0, "CREATE TABLE det_t(x)", ddl_40, 3, 3},
    {"row_number", 0, 0, "CREATE TABLE det_t(x)", ddl_41, 3, 3},
    {"row_number", 0, 0, "CREATE TABLE det_t(x)", ddl_42, 3, 3},
    {"row_number", 0, 0, "CREATE TABLE det_t(x)", ddl_43, 3, 3},
    {"row_number", 0, 2048, "CREATE TABLE det_t(x)", ddl_44, 3, 3},
    {"row_number", 0, 2048, "CREATE TABLE det_t(x)", ddl_45, 3, 3},
    {"row_number", 0, 2048, "CREATE TABLE det_t(x)", ddl_46, 3, 3},
    {"row_number", 0, 2048, "CREATE TABLE det_t(x)", ddl_47, 3, 3},
    {"like", 2, 0, "CREATE TABLE det_t(x)", ddl_48, 3, 3},
    {"like", 2, 0, "CREATE TABLE det_t(x)", ddl_49, 3, 3},
    {"like", 2, 0, "CREATE TABLE det_t(x)", ddl_50, 3, 3},
    {"like", 2, 0, "CREATE TABLE det_t(x)", ddl_51, 3, 3},
    {"like", 2, 2048, "CREATE TABLE det_t(x)", ddl_52, 3, 3},
    {"like", 2, 2048, "CREATE TABLE det_t(x)", ddl_53, 3, 3},
    {"like", 2, 2048, "CREATE TABLE det_t(x)", ddl_54, 3, 3},
    {"like", 2, 2048, "CREATE TABLE det_t(x)", ddl_55, 3, 3},
    {"glob", 2, 0, "CREATE TABLE det_t(x)", ddl_56, 3, 3},
    {"glob", 2, 0, "CREATE TABLE det_t(x)", ddl_57, 3, 3},
    {"glob", 2, 0, "CREATE TABLE det_t(x)", ddl_58, 3, 3},
    {"glob", 2, 0, "CREATE TABLE det_t(x)", ddl_59, 3, 3},
    {"glob", 2, 2048, "CREATE TABLE det_t(x)", ddl_60, 3, 3},
    {"glob", 2, 2048, "CREATE TABLE det_t(x)", ddl_61, 3, 3},
    {"glob", 2, 2048, "CREATE TABLE det_t(x)", ddl_62, 3, 3},
    {"glob", 2, 2048, "CREATE TABLE det_t(x)", ddl_63, 3, 3},
};

static const Step lookup_steps[] = {
    {"determinism.lookup.0", "CREATE TABLE det_t(v)", 0, 101, "[]"},
    {"determinism.lookup.1", "INSERT INTO det_t VALUES(1)", 0, 101, "[]"},
    {"determinism.lookup.2", "PRAGMA schema_version=2147483647", 0, 101, "[]"},
    {"determinism.lookup.3", "ALTER TABLE det_t ADD COLUMN n DEFAULT 9", 0, 101, "[]"},
    {"determinism.lookup.4", "SELECT n FROM det_t", 0, 101, "[[\"9\"]]"},
    {"determinism.lookup.5", "PRAGMA schema_version=-1", 0, 101, "[]"},
    {"determinism.lookup.6", "CREATE TABLE det_u(v)", 0, 101, "[]"},
    {"determinism.lookup.7", "INSERT INTO det_u VALUES(7)", 0, 101, "[]"},
    {"determinism.lookup.8", "SELECT v FROM det_u", 0, 101, "[[\"7\"]]"},
    {"determinism.lookup.9", "PRAGMA schema_version=0", 0, 101, "[]"},
    {"determinism.lookup.10", "DROP TABLE det_u", 0, 101, "[]"},
    {"determinism.lookup.11", "CREATE INDEX det_t_v ON det_t(v)", 0, 101, "[]"},
    {"determinism.lookup.12", "SELECT * FROM det_u", 0, 1, "[]"},
};

static const Step failed_load_steps[][6] = {
    {
        {"determinism.failed_load.registration.0", "SELECT * FROM det_t", 0, 11, "[]"},
        {"determinism.failed_load.registration.1", "SELECT 1", 0, 101, "[[\"1\"]]"},
        {"determinism.failed_load.registration.2", "SELECT * FROM det_t", 11, 11, "[]"},
        {"determinism.failed_load.registration.3", "SELECT 1", 0, 101, "[[\"1\"]]"},
        {"determinism.failed_load.registration.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
        {"determinism.failed_load.registration.5", "SELECT * FROM det_u", 0, 101, "[]"},
    },
    {
        {"determinism.failed_load.foreign_drop.0", "SELECT * FROM det_t", 0, 11, "[]"},
        {"determinism.failed_load.foreign_drop.1", "SELECT 1", 0, 101, "[[\"1\"]]"},
        {"determinism.failed_load.foreign_drop.2", "SELECT * FROM det_t", 11, 11, "[]"},
        {"determinism.failed_load.foreign_drop.3", "SELECT 1", 0, 101, "[[\"1\"]]"},
        {"determinism.failed_load.foreign_drop.4", "SELECT * FROM det_t", 0, 101, "[[\"1\"]]"},
        {"determinism.failed_load.foreign_drop.5", "SELECT * FROM det_u", 1, 1, "[]"},
    },
};
