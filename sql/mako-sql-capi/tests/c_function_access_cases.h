/* Recorded with SQLite 3.50.4. Compare prepare/step, values and recorded callback counts. */
/* sql-function-access-origin-reference-01.json sha256 5a5137da59d6b6d1fc648b2fd591535e320d36851a560373dfc8f0ace28463c3 */
/* sql-cached-function-access-reference-02.json sha256 c5a15e773e8744b46feb094cf17dbd0ed2dec0217e28a22ad0f92a173249c0ae */
/* sql-trusted-schema-cache-reference-01.json sha256 a89500a1b409a4a34020653f116d2fa04e314fb8fc31ca739bfa95959ddc7019 */
/* sql-function-access-edges-reference-01.json sha256 d7873a6066e5c3f438792451f132a04d7c015c9161681c32dc505271915c6715 */
static const Step origin_0[] = {
    {"access.origin.0.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.0.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.0.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.0.3", "SELECT * FROM main.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_1[] = {
    {"access.origin.1.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.1.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.1.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.1.3", "SELECT * FROM main.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_2[] = {
    {"access.origin.2.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.2.1", "CREATE INDEX main.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.2.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.2.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_3[] = {
    {"access.origin.3.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.3.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.3.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.3.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_4[] = {
    {"access.origin.4.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.4.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.4.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.4.3", "SELECT * FROM main.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_5[] = {
    {"access.origin.5.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.5.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.5.2", "INSERT INTO main.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.5.3", "SELECT * FROM main.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_6[] = {
    {"access.origin.6.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.6.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.6.2", "SELECT * FROM main.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.6.3", "SELECT 1 FROM main.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.6.4", "SELECT * FROM main.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_7[] = {
    {"access.origin.7.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.7.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.7.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.7.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_8[] = {
    {"access.origin.8.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.8.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.8.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.8.3", "SELECT * FROM main.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_9[] = {
    {"access.origin.9.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.9.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.9.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.9.3", "SELECT * FROM main.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_10[] = {
    {"access.origin.10.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.10.1", "CREATE INDEX main.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.10.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.10.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_11[] = {
    {"access.origin.11.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.11.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.11.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.11.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_12[] = {
    {"access.origin.12.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.12.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.12.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.12.3", "SELECT * FROM main.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_13[] = {
    {"access.origin.13.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.13.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.13.2", "INSERT INTO main.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.13.3", "SELECT * FROM main.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_14[] = {
    {"access.origin.14.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.14.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.14.2", "SELECT * FROM main.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.14.3", "SELECT 1 FROM main.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.14.4", "SELECT * FROM main.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_15[] = {
    {"access.origin.15.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.15.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.15.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.15.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_16[] = {
    {"access.origin.16.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.16.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 1, 1, "[]", 0},
    {"access.origin.16.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.16.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_17[] = {
    {"access.origin.17.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.17.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 1, 1, "[]", 0},
    {"access.origin.17.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.17.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_18[] = {
    {"access.origin.18.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.18.1", "CREATE INDEX main.i ON t(f(x))", 1, 1, "[]", 0},
    {"access.origin.18.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.18.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_19[] = {
    {"access.origin.19.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.19.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 1, 1, "[]", 0},
    {"access.origin.19.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.19.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_20[] = {
    {"access.origin.20.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.20.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 1, 1, "[]", 0},
    {"access.origin.20.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.20.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_21[] = {
    {"access.origin.21.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.21.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.21.2", "INSERT INTO main.g DEFAULT VALUES", 1, 1, "[]", 0},
    {"access.origin.21.3", "SELECT * FROM main.g", 0, 101, "[]", 0},
};
static const Step origin_22[] = {
    {"access.origin.22.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.22.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.22.2", "SELECT * FROM main.v", 1, 1, "[]", 0},
    {"access.origin.22.3", "SELECT 1 FROM main.v", 1, 1, "[]", 0},
    {"access.origin.22.4", "SELECT * FROM main.v WHERE 0", 1, 1, "[]", 0},
};
static const Step origin_23[] = {
    {"access.origin.23.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.23.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.23.2", "INSERT INTO main.t(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.23.3", "SELECT * FROM main.t", 0, 101, "[]", 0},
};
static const Step origin_24[] = {
    {"access.origin.24.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.24.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 1, 1, "[]", 0},
    {"access.origin.24.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.24.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_25[] = {
    {"access.origin.25.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.25.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 1, 1, "[]", 0},
    {"access.origin.25.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.25.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_26[] = {
    {"access.origin.26.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.26.1", "CREATE INDEX main.i ON t(f(x))", 1, 1, "[]", 0},
    {"access.origin.26.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.26.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_27[] = {
    {"access.origin.27.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.27.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 1, 1, "[]", 0},
    {"access.origin.27.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.27.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_28[] = {
    {"access.origin.28.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.28.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 1, 1, "[]", 0},
    {"access.origin.28.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.28.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_29[] = {
    {"access.origin.29.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.29.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.29.2", "INSERT INTO main.g DEFAULT VALUES", 1, 1, "[]", 0},
    {"access.origin.29.3", "SELECT * FROM main.g", 0, 101, "[]", 0},
};
static const Step origin_30[] = {
    {"access.origin.30.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.30.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.30.2", "SELECT * FROM main.v", 1, 1, "[]", 0},
    {"access.origin.30.3", "SELECT 1 FROM main.v", 1, 1, "[]", 0},
    {"access.origin.30.4", "SELECT * FROM main.v WHERE 0", 1, 1, "[]", 0},
};
static const Step origin_31[] = {
    {"access.origin.31.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.31.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.31.2", "INSERT INTO main.t(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.31.3", "SELECT * FROM main.t", 0, 101, "[]", 0},
};
static const Step origin_32[] = {
    {"access.origin.32.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.32.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 1, 1, "[]", 0},
    {"access.origin.32.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.32.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_33[] = {
    {"access.origin.33.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.33.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 1, 1, "[]", 0},
    {"access.origin.33.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.33.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_34[] = {
    {"access.origin.34.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.34.1", "CREATE INDEX main.i ON t(f(x))", 1, 1, "[]", 0},
    {"access.origin.34.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.34.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_35[] = {
    {"access.origin.35.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.35.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 1, 1, "[]", 0},
    {"access.origin.35.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.35.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_36[] = {
    {"access.origin.36.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.36.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 1, 1, "[]", 0},
    {"access.origin.36.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.36.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_37[] = {
    {"access.origin.37.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.37.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.37.2", "INSERT INTO main.g DEFAULT VALUES", 1, 1, "[]", 0},
    {"access.origin.37.3", "SELECT * FROM main.g", 0, 101, "[]", 0},
};
static const Step origin_38[] = {
    {"access.origin.38.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.38.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.38.2", "SELECT * FROM main.v", 1, 1, "[]", 0},
    {"access.origin.38.3", "SELECT 1 FROM main.v", 1, 1, "[]", 0},
    {"access.origin.38.4", "SELECT * FROM main.v WHERE 0", 1, 1, "[]", 0},
};
static const Step origin_39[] = {
    {"access.origin.39.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.39.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.39.2", "INSERT INTO main.t(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.39.3", "SELECT * FROM main.t", 0, 101, "[]", 0},
};
static const Step origin_40[] = {
    {"access.origin.40.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.40.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.40.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.40.3", "SELECT * FROM main.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_41[] = {
    {"access.origin.41.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.41.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.41.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.41.3", "SELECT * FROM main.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_42[] = {
    {"access.origin.42.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.42.1", "CREATE INDEX main.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.42.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.42.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_43[] = {
    {"access.origin.43.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.43.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.43.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.43.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_44[] = {
    {"access.origin.44.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.44.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.44.2", "INSERT INTO main.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.44.3", "SELECT * FROM main.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_45[] = {
    {"access.origin.45.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.45.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.45.2", "INSERT INTO main.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.45.3", "SELECT * FROM main.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_46[] = {
    {"access.origin.46.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.46.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.46.2", "SELECT * FROM main.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.46.3", "SELECT 1 FROM main.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.46.4", "SELECT * FROM main.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_47[] = {
    {"access.origin.47.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.47.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.47.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.47.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_48[] = {
    {"access.origin.48.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.48.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 1, 1, "[]", 0},
    {"access.origin.48.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.48.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_49[] = {
    {"access.origin.49.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.49.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 1, 1, "[]", 0},
    {"access.origin.49.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.49.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_50[] = {
    {"access.origin.50.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.50.1", "CREATE INDEX main.i ON t(f(x))", 1, 1, "[]", 0},
    {"access.origin.50.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.50.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_51[] = {
    {"access.origin.51.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.51.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 1, 1, "[]", 0},
    {"access.origin.51.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.51.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_52[] = {
    {"access.origin.52.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.52.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 1, 1, "[]", 0},
    {"access.origin.52.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.52.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_53[] = {
    {"access.origin.53.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.53.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.53.2", "INSERT INTO main.g DEFAULT VALUES", 1, 1, "[]", 0},
    {"access.origin.53.3", "SELECT * FROM main.g", 0, 101, "[]", 0},
};
static const Step origin_54[] = {
    {"access.origin.54.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.54.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.54.2", "SELECT * FROM main.v", 1, 1, "[]", 0},
    {"access.origin.54.3", "SELECT 1 FROM main.v", 1, 1, "[]", 0},
    {"access.origin.54.4", "SELECT * FROM main.v WHERE 0", 1, 1, "[]", 0},
};
static const Step origin_55[] = {
    {"access.origin.55.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.55.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.55.2", "INSERT INTO main.t(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.55.3", "SELECT * FROM main.t", 0, 101, "[]", 0},
};
static const Step origin_56[] = {
    {"access.origin.56.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.56.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 1, 1, "[]", 0},
    {"access.origin.56.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.56.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_57[] = {
    {"access.origin.57.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.57.1", "CREATE TABLE main.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 1, 1, "[]", 0},
    {"access.origin.57.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.57.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_58[] = {
    {"access.origin.58.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.58.1", "CREATE INDEX main.i ON t(f(x))", 1, 1, "[]", 0},
    {"access.origin.58.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.58.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_59[] = {
    {"access.origin.59.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.59.1", "CREATE INDEX main.i ON t(x) WHERE f(x)>0", 1, 1, "[]", 0},
    {"access.origin.59.2", "INSERT INTO main.t(x) VALUES(1)", 0, 101, "[]", 0},
    {"access.origin.59.3", "SELECT * FROM main.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_60[] = {
    {"access.origin.60.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.60.1", "CREATE TABLE main.g(x CHECK(f(x)>0))", 1, 1, "[]", 0},
    {"access.origin.60.2", "INSERT INTO main.g(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.60.3", "SELECT * FROM main.g", 1, 1, "[]", 0},
};
static const Step origin_61[] = {
    {"access.origin.61.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.61.1", "CREATE TABLE main.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.61.2", "INSERT INTO main.g DEFAULT VALUES", 1, 1, "[]", 0},
    {"access.origin.61.3", "SELECT * FROM main.g", 0, 101, "[]", 0},
};
static const Step origin_62[] = {
    {"access.origin.62.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.62.1", "CREATE VIEW main.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.62.2", "SELECT * FROM main.v", 1, 1, "[]", 0},
    {"access.origin.62.3", "SELECT 1 FROM main.v", 1, 1, "[]", 0},
    {"access.origin.62.4", "SELECT * FROM main.v WHERE 0", 1, 1, "[]", 0},
};
static const Step origin_63[] = {
    {"access.origin.63.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.63.1", "CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.63.2", "INSERT INTO main.t(x) VALUES(1)", 1, 1, "[]", 0},
    {"access.origin.63.3", "SELECT * FROM main.t", 0, 101, "[]", 0},
};
static const Step origin_64[] = {
    {"access.origin.64.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.64.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.64.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.64.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_65[] = {
    {"access.origin.65.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.65.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.65.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.65.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_66[] = {
    {"access.origin.66.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.66.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.66.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.66.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_67[] = {
    {"access.origin.67.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.67.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.67.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.67.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_68[] = {
    {"access.origin.68.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.68.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.68.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.68.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_69[] = {
    {"access.origin.69.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.69.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.69.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.69.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_70[] = {
    {"access.origin.70.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.70.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.70.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.70.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.70.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_71[] = {
    {"access.origin.71.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.71.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.71.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.71.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_72[] = {
    {"access.origin.72.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.72.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.72.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.72.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_73[] = {
    {"access.origin.73.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.73.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.73.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.73.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_74[] = {
    {"access.origin.74.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.74.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.74.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.74.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_75[] = {
    {"access.origin.75.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.75.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.75.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.75.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_76[] = {
    {"access.origin.76.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.76.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.76.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.76.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_77[] = {
    {"access.origin.77.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.77.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.77.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.77.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_78[] = {
    {"access.origin.78.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.78.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.78.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.78.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.78.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_79[] = {
    {"access.origin.79.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.79.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.79.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.79.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_80[] = {
    {"access.origin.80.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.80.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.80.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.80.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_81[] = {
    {"access.origin.81.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.81.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.81.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.81.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_82[] = {
    {"access.origin.82.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.82.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.82.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.82.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_83[] = {
    {"access.origin.83.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.83.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.83.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.83.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_84[] = {
    {"access.origin.84.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.84.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.84.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.84.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_85[] = {
    {"access.origin.85.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.85.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.85.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.85.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_86[] = {
    {"access.origin.86.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.86.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.86.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.86.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.86.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_87[] = {
    {"access.origin.87.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.87.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.87.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.87.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_88[] = {
    {"access.origin.88.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.88.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.88.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.88.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_89[] = {
    {"access.origin.89.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.89.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.89.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.89.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_90[] = {
    {"access.origin.90.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.90.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.90.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.90.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_91[] = {
    {"access.origin.91.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.91.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.91.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.91.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_92[] = {
    {"access.origin.92.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.92.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.92.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.92.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_93[] = {
    {"access.origin.93.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.93.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.93.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.93.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_94[] = {
    {"access.origin.94.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.94.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.94.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.94.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.94.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_95[] = {
    {"access.origin.95.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.95.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.95.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.95.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_96[] = {
    {"access.origin.96.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.96.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.96.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.96.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_97[] = {
    {"access.origin.97.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.97.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.97.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.97.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_98[] = {
    {"access.origin.98.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.98.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.98.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.98.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_99[] = {
    {"access.origin.99.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.99.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.99.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.99.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_100[] = {
    {"access.origin.100.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.100.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.100.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.100.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_101[] = {
    {"access.origin.101.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.101.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.101.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.101.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_102[] = {
    {"access.origin.102.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.102.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.102.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.102.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.102.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_103[] = {
    {"access.origin.103.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.103.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.103.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.103.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_104[] = {
    {"access.origin.104.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.104.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.104.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.104.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_105[] = {
    {"access.origin.105.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.105.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.105.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.105.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_106[] = {
    {"access.origin.106.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.106.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.106.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.106.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_107[] = {
    {"access.origin.107.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.107.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.107.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.107.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_108[] = {
    {"access.origin.108.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.108.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.108.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.108.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_109[] = {
    {"access.origin.109.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.109.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.109.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.109.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_110[] = {
    {"access.origin.110.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.110.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.110.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.110.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.110.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_111[] = {
    {"access.origin.111.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.111.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.111.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.111.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_112[] = {
    {"access.origin.112.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.112.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.112.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.112.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_113[] = {
    {"access.origin.113.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.113.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.113.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.113.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_114[] = {
    {"access.origin.114.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.114.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.114.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.114.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_115[] = {
    {"access.origin.115.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.115.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.115.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.115.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_116[] = {
    {"access.origin.116.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.116.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.116.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.116.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_117[] = {
    {"access.origin.117.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.117.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.117.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.117.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_118[] = {
    {"access.origin.118.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.118.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.118.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.118.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.118.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_119[] = {
    {"access.origin.119.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.119.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.119.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.119.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_120[] = {
    {"access.origin.120.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.120.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) STORED)", 0, 101, "[]", 0},
    {"access.origin.120.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.120.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 0},
};
static const Step origin_121[] = {
    {"access.origin.121.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.121.1", "CREATE TABLE temp.g(x,y GENERATED ALWAYS AS (f(x)) VIRTUAL)", 0, 101, "[]", 0},
    {"access.origin.121.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.121.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\",\"11\"]]", 1},
};
static const Step origin_122[] = {
    {"access.origin.122.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.122.1", "CREATE INDEX temp.i ON t(f(x))", 0, 101, "[]", 0},
    {"access.origin.122.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.122.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_123[] = {
    {"access.origin.123.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.123.1", "CREATE INDEX temp.i ON t(x) WHERE f(x)>0", 0, 101, "[]", 0},
    {"access.origin.123.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.123.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_124[] = {
    {"access.origin.124.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.124.1", "CREATE TABLE temp.g(x CHECK(f(x)>0))", 0, 101, "[]", 0},
    {"access.origin.124.2", "INSERT INTO temp.g(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.124.3", "SELECT * FROM temp.g", 0, 101, "[[\"1\"]]", 0},
};
static const Step origin_125[] = {
    {"access.origin.125.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.125.1", "CREATE TABLE temp.g(x DEFAULT(f(1)))", 0, 101, "[]", 0},
    {"access.origin.125.2", "INSERT INTO temp.g DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.origin.125.3", "SELECT * FROM temp.g", 0, 101, "[[\"11\"]]", 0},
};
static const Step origin_126[] = {
    {"access.origin.126.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.126.1", "CREATE VIEW temp.v AS SELECT f(1) AS x", 0, 101, "[]", 0},
    {"access.origin.126.2", "SELECT * FROM temp.v", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.126.3", "SELECT 1 FROM temp.v", 0, 101, "[[\"1\"]]", 0},
    {"access.origin.126.4", "SELECT * FROM temp.v WHERE 0", 0, 101, "[]", 0},
};
static const Step origin_127[] = {
    {"access.origin.127.0", "SELECT f(1)", 0, 101, "[[\"11\"]]", 1},
    {"access.origin.127.1", "CREATE TRIGGER temp.tr AFTER INSERT ON t BEGIN SELECT f(new.x); END", 0, 101, "[]", 0},
    {"access.origin.127.2", "INSERT INTO temp.t(x) VALUES(1)", 0, 101, "[]", 1},
    {"access.origin.127.3", "SELECT * FROM temp.t", 0, 101, "[[\"1\"]]", 0},
};
static const Scenario origin_scenarios[] = {
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_0, 4},
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_1, 4},
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_2, 4},
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_3, 4},
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_4, 4},
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_5, 4},
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_6, 5},
    {"CREATE TABLE main.t(x)", 2048, 1, 0, -1, origin_7, 4},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_8, 4},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_9, 4},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_10, 4},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_11, 4},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_12, 4},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_13, 4},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_14, 5},
    {"CREATE TABLE main.t(x)", 2099200, 1, 0, -1, origin_15, 4},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_16, 4},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_17, 4},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_18, 4},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_19, 4},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_20, 4},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_21, 4},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_22, 5},
    {"CREATE TABLE main.t(x)", 526336, 1, 0, -1, origin_23, 4},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_24, 4},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_25, 4},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_26, 4},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_27, 4},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_28, 4},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_29, 4},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_30, 5},
    {"CREATE TABLE main.t(x)", 2623488, 1, 0, -1, origin_31, 4},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_32, 4},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_33, 4},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_34, 4},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_35, 4},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_36, 4},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_37, 4},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_38, 5},
    {"CREATE TABLE main.t(x)", 2048, 0, 0, -1, origin_39, 4},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_40, 4},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_41, 4},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_42, 4},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_43, 4},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_44, 4},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_45, 4},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_46, 5},
    {"CREATE TABLE main.t(x)", 2099200, 0, 0, -1, origin_47, 4},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_48, 4},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_49, 4},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_50, 4},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_51, 4},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_52, 4},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_53, 4},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_54, 5},
    {"CREATE TABLE main.t(x)", 526336, 0, 0, -1, origin_55, 4},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_56, 4},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_57, 4},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_58, 4},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_59, 4},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_60, 4},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_61, 4},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_62, 5},
    {"CREATE TABLE main.t(x)", 2623488, 0, 0, -1, origin_63, 4},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_64, 4},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_65, 4},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_66, 4},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_67, 4},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_68, 4},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_69, 4},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_70, 5},
    {"CREATE TABLE temp.t(x)", 2048, 1, 0, -1, origin_71, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_72, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_73, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_74, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_75, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_76, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_77, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_78, 5},
    {"CREATE TABLE temp.t(x)", 2099200, 1, 0, -1, origin_79, 4},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_80, 4},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_81, 4},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_82, 4},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_83, 4},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_84, 4},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_85, 4},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_86, 5},
    {"CREATE TABLE temp.t(x)", 526336, 1, 0, -1, origin_87, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_88, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_89, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_90, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_91, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_92, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_93, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_94, 5},
    {"CREATE TABLE temp.t(x)", 2623488, 1, 0, -1, origin_95, 4},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_96, 4},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_97, 4},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_98, 4},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_99, 4},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_100, 4},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_101, 4},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_102, 5},
    {"CREATE TABLE temp.t(x)", 2048, 0, 0, -1, origin_103, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_104, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_105, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_106, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_107, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_108, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_109, 4},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_110, 5},
    {"CREATE TABLE temp.t(x)", 2099200, 0, 0, -1, origin_111, 4},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_112, 4},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_113, 4},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_114, 4},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_115, 4},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_116, 4},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_117, 4},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_118, 5},
    {"CREATE TABLE temp.t(x)", 526336, 0, 0, -1, origin_119, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_120, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_121, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_122, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_123, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_124, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_125, 4},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_126, 5},
    {"CREATE TABLE temp.t(x)", 2623488, 0, 0, -1, origin_127, 4},
};
static const Step cached_0[] = {
    {"access.cached.0.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.0.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.0.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_1[] = {
    {"access.cached.1.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.1.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\",\"11\"]]", -1},
    {"access.cached.1.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_2[] = {
    {"access.cached.2.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.2.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.2.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_3[] = {
    {"access.cached.3.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.3.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.3.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_4[] = {
    {"access.cached.4.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.4.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.4.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_5[] = {
    {"access.cached.5.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.5.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.5.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_6[] = {
    {"access.cached.6.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.6.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.6.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_7[] = {
    {"access.cached.7.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.7.1", "UPDATE t SET z=1", 1, 1, "[]", -1},
    {"access.cached.7.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_8[] = {
    {"access.cached.8.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.8.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.8.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_9[] = {
    {"access.cached.9.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.9.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.9.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_10[] = {
    {"access.cached.10.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.10.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.10.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_11[] = {
    {"access.cached.11.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.11.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.11.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_12[] = {
    {"access.cached.12.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.12.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.12.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_13[] = {
    {"access.cached.13.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.13.1", "UPDATE t SET z=1 WHERE 0", 1, 1, "[]", -1},
    {"access.cached.13.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_14[] = {
    {"access.cached.14.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.14.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.14.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_15[] = {
    {"access.cached.15.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.15.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.15.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_16[] = {
    {"access.cached.16.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.16.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\",\"11\"]]", -1},
    {"access.cached.16.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_17[] = {
    {"access.cached.17.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.17.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.17.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_18[] = {
    {"access.cached.18.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.18.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.18.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_19[] = {
    {"access.cached.19.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.19.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.19.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_20[] = {
    {"access.cached.20.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.20.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.20.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_21[] = {
    {"access.cached.21.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.21.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.21.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_22[] = {
    {"access.cached.22.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.22.1", "UPDATE t SET z=1", 1, 1, "[]", -1},
    {"access.cached.22.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_23[] = {
    {"access.cached.23.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.23.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.23.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_24[] = {
    {"access.cached.24.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.24.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.24.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_25[] = {
    {"access.cached.25.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.25.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.25.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_26[] = {
    {"access.cached.26.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.26.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.26.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_27[] = {
    {"access.cached.27.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.27.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.27.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_28[] = {
    {"access.cached.28.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.28.1", "UPDATE t SET z=1 WHERE 0", 1, 1, "[]", -1},
    {"access.cached.28.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_29[] = {
    {"access.cached.29.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.29.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.29.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_30[] = {
    {"access.cached.30.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.30.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.30.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_31[] = {
    {"access.cached.31.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.31.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\",\"11\"]]", -1},
    {"access.cached.31.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_32[] = {
    {"access.cached.32.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.32.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.32.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_33[] = {
    {"access.cached.33.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.33.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.33.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_34[] = {
    {"access.cached.34.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.34.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.34.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_35[] = {
    {"access.cached.35.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.35.1", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", -1},
    {"access.cached.35.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[null,\"0\"],[\"1\",\"0\"]]", -1},
};
static const Step cached_36[] = {
    {"access.cached.36.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.36.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.36.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_37[] = {
    {"access.cached.37.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.37.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.37.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_38[] = {
    {"access.cached.38.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.38.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.38.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_39[] = {
    {"access.cached.39.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.39.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.39.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_40[] = {
    {"access.cached.40.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.40.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.40.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_41[] = {
    {"access.cached.41.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.41.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.41.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_42[] = {
    {"access.cached.42.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.42.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.42.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_43[] = {
    {"access.cached.43.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.43.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.43.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_44[] = {
    {"access.cached.44.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.44.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.44.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_45[] = {
    {"access.cached.45.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.45.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.45.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_46[] = {
    {"access.cached.46.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.46.1", "SELECT * FROM t", 1, 1, "[]", -1},
    {"access.cached.46.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_47[] = {
    {"access.cached.47.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.47.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.47.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_48[] = {
    {"access.cached.48.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.48.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.48.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_49[] = {
    {"access.cached.49.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.49.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.49.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_50[] = {
    {"access.cached.50.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.50.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.50.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_51[] = {
    {"access.cached.51.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.51.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.51.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_52[] = {
    {"access.cached.52.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.52.1", "UPDATE t SET z=1", 1, 1, "[]", -1},
    {"access.cached.52.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_53[] = {
    {"access.cached.53.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.53.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.53.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_54[] = {
    {"access.cached.54.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.54.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.54.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_55[] = {
    {"access.cached.55.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.55.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.55.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_56[] = {
    {"access.cached.56.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.56.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.56.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_57[] = {
    {"access.cached.57.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.57.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.57.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_58[] = {
    {"access.cached.58.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.58.1", "UPDATE t SET z=1 WHERE 0", 1, 1, "[]", -1},
    {"access.cached.58.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_59[] = {
    {"access.cached.59.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.59.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.59.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_60[] = {
    {"access.cached.60.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.60.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.60.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_61[] = {
    {"access.cached.61.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.61.1", "SELECT * FROM t", 1, 1, "[]", -1},
    {"access.cached.61.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_62[] = {
    {"access.cached.62.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.62.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.62.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_63[] = {
    {"access.cached.63.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.63.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.63.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_64[] = {
    {"access.cached.64.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.64.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.64.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_65[] = {
    {"access.cached.65.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.65.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.65.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_66[] = {
    {"access.cached.66.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.66.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.66.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_67[] = {
    {"access.cached.67.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.67.1", "UPDATE t SET z=1", 1, 1, "[]", -1},
    {"access.cached.67.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_68[] = {
    {"access.cached.68.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.68.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.68.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_69[] = {
    {"access.cached.69.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.69.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.69.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_70[] = {
    {"access.cached.70.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.70.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.70.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_71[] = {
    {"access.cached.71.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.71.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.71.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_72[] = {
    {"access.cached.72.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.72.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.72.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_73[] = {
    {"access.cached.73.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.73.1", "UPDATE t SET z=1 WHERE 0", 1, 1, "[]", -1},
    {"access.cached.73.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_74[] = {
    {"access.cached.74.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.74.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.74.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_75[] = {
    {"access.cached.75.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.75.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.75.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_76[] = {
    {"access.cached.76.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.76.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\",\"11\"]]", -1},
    {"access.cached.76.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_77[] = {
    {"access.cached.77.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.77.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.77.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_78[] = {
    {"access.cached.78.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.78.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.78.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_79[] = {
    {"access.cached.79.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.79.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.79.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_80[] = {
    {"access.cached.80.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.80.1", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", -1},
    {"access.cached.80.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[null,\"0\"],[\"1\",\"0\"]]", -1},
};
static const Step cached_81[] = {
    {"access.cached.81.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.81.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.81.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_82[] = {
    {"access.cached.82.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.82.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.82.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_83[] = {
    {"access.cached.83.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.83.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.83.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_84[] = {
    {"access.cached.84.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.84.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.84.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_85[] = {
    {"access.cached.85.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.85.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.85.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_86[] = {
    {"access.cached.86.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.86.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.86.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_87[] = {
    {"access.cached.87.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.87.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.87.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_88[] = {
    {"access.cached.88.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.88.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.88.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_89[] = {
    {"access.cached.89.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.89.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.89.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_90[] = {
    {"access.cached.90.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.90.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.90.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_91[] = {
    {"access.cached.91.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.91.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.91.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_92[] = {
    {"access.cached.92.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.92.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.92.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_93[] = {
    {"access.cached.93.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.93.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.93.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_94[] = {
    {"access.cached.94.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.94.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.94.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_95[] = {
    {"access.cached.95.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.95.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.95.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_96[] = {
    {"access.cached.96.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.96.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.96.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_97[] = {
    {"access.cached.97.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.97.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.97.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_98[] = {
    {"access.cached.98.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.98.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.98.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_99[] = {
    {"access.cached.99.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.99.1", "REINDEX", 1, 1, "[]", -1},
    {"access.cached.99.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_100[] = {
    {"access.cached.100.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.100.1", "DELETE FROM t WHERE x=1", 1, 1, "[]", -1},
    {"access.cached.100.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_101[] = {
    {"access.cached.101.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.101.1", "DELETE FROM t WHERE 0", 1, 1, "[]", -1},
    {"access.cached.101.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_102[] = {
    {"access.cached.102.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.102.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.102.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_103[] = {
    {"access.cached.103.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.103.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.103.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_104[] = {
    {"access.cached.104.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.104.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.104.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_105[] = {
    {"access.cached.105.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.105.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.105.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_106[] = {
    {"access.cached.106.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.106.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.106.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_107[] = {
    {"access.cached.107.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.107.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.107.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_108[] = {
    {"access.cached.108.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.108.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.108.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_109[] = {
    {"access.cached.109.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.109.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.109.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_110[] = {
    {"access.cached.110.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.110.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.110.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_111[] = {
    {"access.cached.111.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.111.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.111.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_112[] = {
    {"access.cached.112.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.112.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.112.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_113[] = {
    {"access.cached.113.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.113.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.113.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_114[] = {
    {"access.cached.114.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.114.1", "REINDEX", 1, 1, "[]", -1},
    {"access.cached.114.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_115[] = {
    {"access.cached.115.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.115.1", "DELETE FROM t WHERE x=1", 1, 1, "[]", -1},
    {"access.cached.115.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_116[] = {
    {"access.cached.116.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.116.1", "DELETE FROM t WHERE 0", 1, 1, "[]", -1},
    {"access.cached.116.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_117[] = {
    {"access.cached.117.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.117.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.117.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_118[] = {
    {"access.cached.118.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.118.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.118.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_119[] = {
    {"access.cached.119.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.119.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.119.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_120[] = {
    {"access.cached.120.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.120.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.120.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_121[] = {
    {"access.cached.121.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.121.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.121.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_122[] = {
    {"access.cached.122.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.122.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.122.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_123[] = {
    {"access.cached.123.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.123.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.123.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_124[] = {
    {"access.cached.124.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.124.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.124.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_125[] = {
    {"access.cached.125.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.125.1", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", -1},
    {"access.cached.125.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[null,\"0\"],[\"1\",\"0\"]]", -1},
};
static const Step cached_126[] = {
    {"access.cached.126.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.126.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.126.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_127[] = {
    {"access.cached.127.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.127.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.127.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_128[] = {
    {"access.cached.128.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.128.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.128.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_129[] = {
    {"access.cached.129.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.129.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.129.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_130[] = {
    {"access.cached.130.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.130.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.130.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_131[] = {
    {"access.cached.131.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.131.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.131.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_132[] = {
    {"access.cached.132.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.132.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.132.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_133[] = {
    {"access.cached.133.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.133.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.133.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_134[] = {
    {"access.cached.134.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.134.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.134.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_135[] = {
    {"access.cached.135.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.135.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.135.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_136[] = {
    {"access.cached.136.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.136.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.136.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_137[] = {
    {"access.cached.137.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.137.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.137.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_138[] = {
    {"access.cached.138.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.138.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.138.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_139[] = {
    {"access.cached.139.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.139.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.139.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_140[] = {
    {"access.cached.140.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.140.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.140.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_141[] = {
    {"access.cached.141.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.141.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.141.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_142[] = {
    {"access.cached.142.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.142.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.142.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_143[] = {
    {"access.cached.143.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.143.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.143.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_144[] = {
    {"access.cached.144.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.144.1", "REINDEX", 1, 1, "[]", -1},
    {"access.cached.144.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_145[] = {
    {"access.cached.145.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.145.1", "DELETE FROM t WHERE x=1", 1, 1, "[]", -1},
    {"access.cached.145.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_146[] = {
    {"access.cached.146.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.146.1", "DELETE FROM t WHERE 0", 1, 1, "[]", -1},
    {"access.cached.146.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_147[] = {
    {"access.cached.147.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.147.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.147.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_148[] = {
    {"access.cached.148.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.148.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.148.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_149[] = {
    {"access.cached.149.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.149.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.149.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_150[] = {
    {"access.cached.150.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.150.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.150.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_151[] = {
    {"access.cached.151.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.151.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.151.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_152[] = {
    {"access.cached.152.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.152.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.152.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_153[] = {
    {"access.cached.153.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.153.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.153.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_154[] = {
    {"access.cached.154.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.154.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.154.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_155[] = {
    {"access.cached.155.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.155.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.155.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_156[] = {
    {"access.cached.156.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.156.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.156.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_157[] = {
    {"access.cached.157.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.157.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.157.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_158[] = {
    {"access.cached.158.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.158.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.158.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_159[] = {
    {"access.cached.159.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.159.1", "REINDEX", 1, 1, "[]", -1},
    {"access.cached.159.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_160[] = {
    {"access.cached.160.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.160.1", "DELETE FROM t WHERE x=1", 1, 1, "[]", -1},
    {"access.cached.160.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_161[] = {
    {"access.cached.161.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.161.1", "DELETE FROM t WHERE 0", 1, 1, "[]", -1},
    {"access.cached.161.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_162[] = {
    {"access.cached.162.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.162.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.162.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_163[] = {
    {"access.cached.163.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.163.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.163.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_164[] = {
    {"access.cached.164.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.164.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.164.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_165[] = {
    {"access.cached.165.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.165.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.165.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_166[] = {
    {"access.cached.166.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.166.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.166.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_167[] = {
    {"access.cached.167.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.167.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.167.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_168[] = {
    {"access.cached.168.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.168.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.168.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_169[] = {
    {"access.cached.169.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.169.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.169.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_170[] = {
    {"access.cached.170.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.170.1", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", -1},
    {"access.cached.170.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[null,\"0\"],[\"1\",\"0\"]]", -1},
};
static const Step cached_171[] = {
    {"access.cached.171.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.171.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.171.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_172[] = {
    {"access.cached.172.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.172.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.172.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_173[] = {
    {"access.cached.173.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.173.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.173.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_174[] = {
    {"access.cached.174.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.174.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.174.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_175[] = {
    {"access.cached.175.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.175.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.175.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_176[] = {
    {"access.cached.176.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.176.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.176.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_177[] = {
    {"access.cached.177.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.177.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.177.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_178[] = {
    {"access.cached.178.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.178.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.178.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_179[] = {
    {"access.cached.179.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.179.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.179.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_180[] = {
    {"access.cached.180.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.180.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.180.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_181[] = {
    {"access.cached.181.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.181.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.181.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_182[] = {
    {"access.cached.182.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.182.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.182.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_183[] = {
    {"access.cached.183.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.183.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.183.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_184[] = {
    {"access.cached.184.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.184.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.184.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_185[] = {
    {"access.cached.185.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.185.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.185.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_186[] = {
    {"access.cached.186.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.186.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.186.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_187[] = {
    {"access.cached.187.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.187.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.187.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_188[] = {
    {"access.cached.188.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.188.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.188.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_189[] = {
    {"access.cached.189.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.189.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.189.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_190[] = {
    {"access.cached.190.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.190.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.190.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_191[] = {
    {"access.cached.191.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.191.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.191.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_192[] = {
    {"access.cached.192.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.192.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.192.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_193[] = {
    {"access.cached.193.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.193.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.193.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_194[] = {
    {"access.cached.194.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.194.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.194.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_195[] = {
    {"access.cached.195.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.195.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.195.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_196[] = {
    {"access.cached.196.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.196.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.196.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_197[] = {
    {"access.cached.197.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.197.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.197.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_198[] = {
    {"access.cached.198.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.198.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.198.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_199[] = {
    {"access.cached.199.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.199.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.cached.199.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_200[] = {
    {"access.cached.200.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.200.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.200.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_201[] = {
    {"access.cached.201.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.201.1", "UPDATE t SET x=2", 1, 1, "[]", -1},
    {"access.cached.201.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_202[] = {
    {"access.cached.202.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.202.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.202.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_203[] = {
    {"access.cached.203.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.203.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.203.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_204[] = {
    {"access.cached.204.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.204.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.204.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_205[] = {
    {"access.cached.205.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.205.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.205.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_206[] = {
    {"access.cached.206.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.206.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.206.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_207[] = {
    {"access.cached.207.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.207.1", "UPDATE t SET x=x WHERE 0", 1, 1, "[]", -1},
    {"access.cached.207.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_208[] = {
    {"access.cached.208.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.208.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.208.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_209[] = {
    {"access.cached.209.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.209.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.209.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_210[] = {
    {"access.cached.210.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.210.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.210.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_211[] = {
    {"access.cached.211.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.211.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.211.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_212[] = {
    {"access.cached.212.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.212.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.212.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_213[] = {
    {"access.cached.213.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.213.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.213.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_214[] = {
    {"access.cached.214.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.214.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.214.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_215[] = {
    {"access.cached.215.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.215.1", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", -1},
    {"access.cached.215.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[null,\"0\"],[\"1\",\"0\"]]", -1},
};
static const Step cached_216[] = {
    {"access.cached.216.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.216.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.216.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_217[] = {
    {"access.cached.217.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.217.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.217.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_218[] = {
    {"access.cached.218.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.218.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.218.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_219[] = {
    {"access.cached.219.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.219.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.219.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_220[] = {
    {"access.cached.220.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.220.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.220.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_221[] = {
    {"access.cached.221.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.221.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.221.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_222[] = {
    {"access.cached.222.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.222.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.222.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_223[] = {
    {"access.cached.223.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.223.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.223.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_224[] = {
    {"access.cached.224.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.224.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.224.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_225[] = {
    {"access.cached.225.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.225.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.225.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_226[] = {
    {"access.cached.226.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.226.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.226.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_227[] = {
    {"access.cached.227.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.227.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.227.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_228[] = {
    {"access.cached.228.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.228.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.228.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_229[] = {
    {"access.cached.229.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.229.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.229.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_230[] = {
    {"access.cached.230.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.230.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.230.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_231[] = {
    {"access.cached.231.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.231.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.231.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_232[] = {
    {"access.cached.232.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.232.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.232.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_233[] = {
    {"access.cached.233.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.233.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.233.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_234[] = {
    {"access.cached.234.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.234.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.234.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_235[] = {
    {"access.cached.235.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.235.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.235.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_236[] = {
    {"access.cached.236.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.236.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.236.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_237[] = {
    {"access.cached.237.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.237.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.237.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_238[] = {
    {"access.cached.238.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.238.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.238.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_239[] = {
    {"access.cached.239.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.239.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.239.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_240[] = {
    {"access.cached.240.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.240.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.240.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_241[] = {
    {"access.cached.241.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.241.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.241.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_242[] = {
    {"access.cached.242.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.242.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.242.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_243[] = {
    {"access.cached.243.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.243.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.243.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_244[] = {
    {"access.cached.244.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.244.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.244.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_245[] = {
    {"access.cached.245.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.245.1", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.cached.245.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_246[] = {
    {"access.cached.246.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.246.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.246.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_247[] = {
    {"access.cached.247.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.247.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.247.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_248[] = {
    {"access.cached.248.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.248.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.248.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_249[] = {
    {"access.cached.249.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.249.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.249.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_250[] = {
    {"access.cached.250.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.250.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.250.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_251[] = {
    {"access.cached.251.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.251.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.251.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_252[] = {
    {"access.cached.252.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.252.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.252.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_253[] = {
    {"access.cached.253.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.253.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.253.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_254[] = {
    {"access.cached.254.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.254.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.254.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_255[] = {
    {"access.cached.255.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.255.1", "SELECT x FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.255.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_256[] = {
    {"access.cached.256.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.256.1", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", -1},
    {"access.cached.256.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_257[] = {
    {"access.cached.257.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.257.1", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.257.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_258[] = {
    {"access.cached.258.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.258.1", "SELECT 1 FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.258.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_259[] = {
    {"access.cached.259.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.259.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.cached.259.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"2\",\"0\"]]", -1},
};
static const Step cached_260[] = {
    {"access.cached.260.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.260.1", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", -1},
    {"access.cached.260.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"],[\"11\",\"0\"]]", -1},
};
static const Step cached_261[] = {
    {"access.cached.261.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.261.1", "UPDATE t SET x=2", 0, 101, "[]", -1},
    {"access.cached.261.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"2\",\"0\"]]", -1},
};
static const Step cached_262[] = {
    {"access.cached.262.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.262.1", "UPDATE t SET z=1", 0, 101, "[]", -1},
    {"access.cached.262.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"1\"]]", -1},
};
static const Step cached_263[] = {
    {"access.cached.263.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.263.1", "DELETE FROM t", 0, 101, "[]", -1},
    {"access.cached.263.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_264[] = {
    {"access.cached.264.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.264.1", "REINDEX", 0, 101, "[]", -1},
    {"access.cached.264.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_265[] = {
    {"access.cached.265.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.265.1", "DELETE FROM t WHERE x=1", 0, 101, "[]", -1},
    {"access.cached.265.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[]", -1},
};
static const Step cached_266[] = {
    {"access.cached.266.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.266.1", "DELETE FROM t WHERE 0", 0, 101, "[]", -1},
    {"access.cached.266.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_267[] = {
    {"access.cached.267.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.267.1", "UPDATE t SET x=x WHERE 0", 0, 101, "[]", -1},
    {"access.cached.267.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_268[] = {
    {"access.cached.268.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.268.1", "UPDATE t SET z=1 WHERE 0", 0, 101, "[]", -1},
    {"access.cached.268.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Step cached_269[] = {
    {"access.cached.269.0", "SELECT f(7)", 0, 101, "[[\"17\"]]", -1},
    {"access.cached.269.1", "SELECT x FROM t WHERE f(x)>0", 0, 101, "[[\"1\"]]", -1},
    {"access.cached.269.2", "SELECT x,z FROM t ORDER BY x,z", 0, 101, "[[\"1\",\"0\"]]", -1},
};
static const Scenario cached_scenarios[] = {
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_0, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_1, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_2, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_3, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_4, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_5, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_6, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_7, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_8, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_9, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_10, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_11, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_12, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_13, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_14, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_15, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_16, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_17, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_18, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_19, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_20, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_21, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_22, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_23, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_24, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_25, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_26, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_27, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_28, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_29, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_30, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_31, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_32, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_33, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_34, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_35, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_36, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_37, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_38, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_39, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_40, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_41, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_42, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_43, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_44, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_45, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_46, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_47, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_48, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_49, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_50, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_51, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_52, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_53, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_54, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_55, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_56, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_57, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_58, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_59, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_60, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_61, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_62, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_63, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_64, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_65, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_66, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_67, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_68, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_69, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_70, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_71, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_72, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_73, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_74, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_75, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_76, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_77, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_78, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_79, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_80, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_81, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_82, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_83, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_84, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_85, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_86, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_87, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_88, 3},
    {"CREATE TABLE t(x,z DEFAULT 0,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_89, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_90, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_91, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_92, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_93, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_94, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_95, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_96, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_97, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_98, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_99, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_100, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_101, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_102, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_103, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_104, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_105, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_106, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_107, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_108, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_109, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_110, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_111, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_112, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_113, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_114, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_115, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_116, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_117, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_118, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_119, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_120, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_121, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_122, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_123, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_124, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_125, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_126, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_127, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_128, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_129, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_130, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_131, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_132, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_133, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_134, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_135, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_136, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_137, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_138, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_139, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_140, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_141, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_142, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_143, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_144, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_145, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_146, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_147, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_148, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_149, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_150, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_151, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_152, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_153, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_154, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_155, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_156, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_157, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_158, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_159, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_160, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_161, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_162, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_163, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_164, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_165, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_166, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_167, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_168, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_169, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_170, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_171, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_172, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_173, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_174, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_175, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_176, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_177, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_178, 3},
    {"CREATE TABLE t(x,z DEFAULT 0); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_179, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_180, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_181, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_182, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_183, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_184, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_185, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_186, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_187, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_188, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_189, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_190, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_191, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_192, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_193, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_194, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_195, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_196, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_197, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_198, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_199, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_200, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_201, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_202, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_203, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_204, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_205, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_206, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_207, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_208, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_209, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_210, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_211, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_212, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_213, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_214, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_215, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_216, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_217, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_218, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_219, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_220, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_221, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_222, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_223, 3},
    {"CREATE TABLE t(x CHECK(f(x)>0),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_224, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_225, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_226, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_227, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_228, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_229, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_230, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_231, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_232, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_233, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_234, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_235, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_236, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_237, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_238, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, cached_239, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_240, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_241, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_242, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_243, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_244, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_245, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_246, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_247, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_248, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_249, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_250, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_251, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_252, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_253, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, cached_254, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_255, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_256, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_257, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_258, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_259, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_260, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_261, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_262, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_263, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_264, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_265, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_266, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_267, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_268, 3},
    {"CREATE TABLE t(x DEFAULT(f(1)),z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, cached_269, 3},
};
static const Step reopen_0[] = {
    {"access.reopen.0.0", "SELECT * FROM t", 0, 101, "[[\"1\",\"11\"]]", -1},
    {"access.reopen.0.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.reopen.0.2", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.reopen.0.3", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.0.4", "SELECT * FROM t", 0, 101, "[[\"1\",\"11\"]]", -1},
};
static const Step reopen_1[] = {
    {"access.reopen.1.0", "SELECT * FROM t", 11, 11, "[]", -1},
    {"access.reopen.1.1", "INSERT INTO t(x) VALUES(2)", 11, 11, "[]", -1},
    {"access.reopen.1.2", "INSERT INTO t DEFAULT VALUES", 11, 11, "[]", -1},
    {"access.reopen.1.3", "SELECT count(*) FROM t", 11, 11, "[]", -1},
    {"access.reopen.1.4", "SELECT * FROM t", 0, 101, "[[\"1\",\"11\"]]", -1},
};
static const Step reopen_2[] = {
    {"access.reopen.2.0", "SELECT * FROM t", 1, 1, "[]", -1},
    {"access.reopen.2.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.reopen.2.2", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.reopen.2.3", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.2.4", "SELECT * FROM t", 0, 101, "[[\"1\",\"11\"]]", -1},
};
static const Step reopen_3[] = {
    {"access.reopen.3.0", "SELECT * FROM t", 11, 11, "[]", -1},
    {"access.reopen.3.1", "INSERT INTO t(x) VALUES(2)", 11, 11, "[]", -1},
    {"access.reopen.3.2", "INSERT INTO t DEFAULT VALUES", 11, 11, "[]", -1},
    {"access.reopen.3.3", "SELECT count(*) FROM t", 11, 11, "[]", -1},
    {"access.reopen.3.4", "SELECT * FROM t", 0, 101, "[[\"1\",\"11\"]]", -1},
};
static const Step reopen_4[] = {
    {"access.reopen.4.0", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.4.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.reopen.4.2", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.reopen.4.3", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.4.4", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
};
static const Step reopen_5[] = {
    {"access.reopen.5.0", "SELECT * FROM t", 11, 11, "[]", -1},
    {"access.reopen.5.1", "INSERT INTO t(x) VALUES(2)", 11, 11, "[]", -1},
    {"access.reopen.5.2", "INSERT INTO t DEFAULT VALUES", 11, 11, "[]", -1},
    {"access.reopen.5.3", "SELECT count(*) FROM t", 11, 11, "[]", -1},
    {"access.reopen.5.4", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
};
static const Step reopen_6[] = {
    {"access.reopen.6.0", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.6.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.reopen.6.2", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.reopen.6.3", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.6.4", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
};
static const Step reopen_7[] = {
    {"access.reopen.7.0", "SELECT * FROM t", 11, 11, "[]", -1},
    {"access.reopen.7.1", "INSERT INTO t(x) VALUES(2)", 11, 11, "[]", -1},
    {"access.reopen.7.2", "INSERT INTO t DEFAULT VALUES", 11, 11, "[]", -1},
    {"access.reopen.7.3", "SELECT count(*) FROM t", 11, 11, "[]", -1},
    {"access.reopen.7.4", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
};
static const Step reopen_8[] = {
    {"access.reopen.8.0", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.8.1", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", -1},
    {"access.reopen.8.2", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.reopen.8.3", "SELECT count(*) FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.8.4", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
};
static const Step reopen_9[] = {
    {"access.reopen.9.0", "SELECT * FROM t", 11, 11, "[]", -1},
    {"access.reopen.9.1", "INSERT INTO t(x) VALUES(2)", 11, 11, "[]", -1},
    {"access.reopen.9.2", "INSERT INTO t DEFAULT VALUES", 11, 11, "[]", -1},
    {"access.reopen.9.3", "SELECT count(*) FROM t", 11, 11, "[]", -1},
    {"access.reopen.9.4", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
};
static const Step reopen_10[] = {
    {"access.reopen.10.0", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.10.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.reopen.10.2", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.reopen.10.3", "SELECT count(*) FROM t", 0, 101, "[[\"2\"]]", -1},
    {"access.reopen.10.4", "SELECT * FROM t", 0, 101, "[[\"1\"],[\"2\"]]", -1},
};
static const Step reopen_11[] = {
    {"access.reopen.11.0", "SELECT * FROM t", 0, 101, "[[\"1\"]]", -1},
    {"access.reopen.11.1", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", -1},
    {"access.reopen.11.2", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", -1},
    {"access.reopen.11.3", "SELECT count(*) FROM t", 0, 101, "[[\"2\"]]", -1},
    {"access.reopen.11.4", "SELECT * FROM t", 0, 101, "[[\"1\"],[\"2\"]]", -1},
};
static const Scenario reopen_scenarios[] = {
    {"CREATE TABLE t(x,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, 4, reopen_0, 5},
    {"CREATE TABLE t(x,y AS(f(x)) STORED); INSERT INTO t(x) VALUES(1)", 2048, 0, 2, 4, reopen_1, 5},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, 4, reopen_2, 5},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 2, 4, reopen_3, 5},
    {"CREATE TABLE t(x); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, 4, reopen_4, 5},
    {"CREATE TABLE t(x); CREATE INDEX i ON t(f(x)); INSERT INTO t(x) VALUES(1)", 2048, 0, 2, 4, reopen_5, 5},
    {"CREATE TABLE t(x); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 1, 4, reopen_6, 5},
    {"CREATE TABLE t(x); CREATE INDEX i ON t(x) WHERE f(x)>0; INSERT INTO t(x) VALUES(1)", 2048, 0, 2, 4, reopen_7, 5},
    {"CREATE TABLE t(x CHECK(f(x)>0)); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, 4, reopen_8, 5},
    {"CREATE TABLE t(x CHECK(f(x)>0)); INSERT INTO t(x) VALUES(1)", 2048, 0, 2, 4, reopen_9, 5},
    {"CREATE TABLE t(x DEFAULT(f(1))); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, 4, reopen_10, 5},
    {"CREATE TABLE t(x DEFAULT(f(1))); INSERT INTO t(x) VALUES(1)", 2048, 0, 2, 4, reopen_11, 5},
};
static const Step edges_0[] = {
    {"access.edges.0.0", "SELECT y FROM t", 1, 1, "[]", 0},
    {"access.edges.0.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_1[] = {
    {"access.edges.1.0", "SELECT y FROM t WHERE 0", 1, 1, "[]", 0},
    {"access.edges.1.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_2[] = {
    {"access.edges.2.0", "SELECT x FROM t WHERE y>0", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.2.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_3[] = {
    {"access.edges.3.0", "DELETE FROM t WHERE x=1", 1, 1, "[]", 0},
    {"access.edges.3.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_4[] = {
    {"access.edges.4.0", "DELETE FROM t WHERE 0", 1, 1, "[]", 0},
    {"access.edges.4.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_5[] = {
    {"access.edges.5.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.5.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_6[] = {
    {"access.edges.6.0", "REINDEX", 1, 1, "[]", 0},
    {"access.edges.6.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_7[] = {
    {"access.edges.7.0", "SELECT y FROM t", 1, 1, "[]", 0},
    {"access.edges.7.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_8[] = {
    {"access.edges.8.0", "SELECT y FROM t WHERE 0", 1, 1, "[]", 0},
    {"access.edges.8.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_9[] = {
    {"access.edges.9.0", "SELECT x FROM t WHERE y>0", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.9.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_10[] = {
    {"access.edges.10.0", "DELETE FROM t WHERE x=1", 1, 1, "[]", 0},
    {"access.edges.10.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_11[] = {
    {"access.edges.11.0", "DELETE FROM t WHERE 0", 1, 1, "[]", 0},
    {"access.edges.11.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_12[] = {
    {"access.edges.12.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.12.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_13[] = {
    {"access.edges.13.0", "REINDEX", 1, 1, "[]", 0},
    {"access.edges.13.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_14[] = {
    {"access.edges.14.0", "SELECT y FROM t", 0, 101, "[[\"11\"]]", 1},
    {"access.edges.14.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_15[] = {
    {"access.edges.15.0", "SELECT y FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.15.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_16[] = {
    {"access.edges.16.0", "SELECT x FROM t WHERE y>0", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.16.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_17[] = {
    {"access.edges.17.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.17.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_18[] = {
    {"access.edges.18.0", "DELETE FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.18.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_19[] = {
    {"access.edges.19.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.19.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_20[] = {
    {"access.edges.20.0", "REINDEX", 0, 101, "[]", 1},
    {"access.edges.20.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_21[] = {
    {"access.edges.21.0", "SELECT z FROM t", 1, 1, "[]", 0},
    {"access.edges.21.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_22[] = {
    {"access.edges.22.0", "SELECT z FROM t WHERE 0", 1, 1, "[]", 0},
    {"access.edges.22.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_23[] = {
    {"access.edges.23.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.23.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_24[] = {
    {"access.edges.24.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.24.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_25[] = {
    {"access.edges.25.0", "DELETE FROM t RETURNING x", 1, 1, "[]", 0},
    {"access.edges.25.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_26[] = {
    {"access.edges.26.0", "DELETE FROM t RETURNING z", 1, 1, "[]", 0},
    {"access.edges.26.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_27[] = {
    {"access.edges.27.0", "SELECT z FROM t", 1, 1, "[]", 0},
    {"access.edges.27.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_28[] = {
    {"access.edges.28.0", "SELECT z FROM t WHERE 0", 1, 1, "[]", 0},
    {"access.edges.28.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_29[] = {
    {"access.edges.29.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.29.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_30[] = {
    {"access.edges.30.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.30.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_31[] = {
    {"access.edges.31.0", "DELETE FROM t RETURNING x", 1, 1, "[]", 0},
    {"access.edges.31.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_32[] = {
    {"access.edges.32.0", "DELETE FROM t RETURNING z", 1, 1, "[]", 0},
    {"access.edges.32.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_33[] = {
    {"access.edges.33.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 1},
    {"access.edges.33.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_34[] = {
    {"access.edges.34.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.34.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_35[] = {
    {"access.edges.35.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.35.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_36[] = {
    {"access.edges.36.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.36.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_37[] = {
    {"access.edges.37.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 2},
    {"access.edges.37.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_38[] = {
    {"access.edges.38.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 2},
    {"access.edges.38.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_39[] = {
    {"access.edges.39.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.39.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_40[] = {
    {"access.edges.40.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.40.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_41[] = {
    {"access.edges.41.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.41.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_42[] = {
    {"access.edges.42.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.42.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_43[] = {
    {"access.edges.43.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.43.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_44[] = {
    {"access.edges.44.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.44.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_45[] = {
    {"access.edges.45.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.45.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_46[] = {
    {"access.edges.46.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.46.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_47[] = {
    {"access.edges.47.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.47.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_48[] = {
    {"access.edges.48.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.48.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_49[] = {
    {"access.edges.49.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.49.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_50[] = {
    {"access.edges.50.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.50.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_51[] = {
    {"access.edges.51.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.51.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_52[] = {
    {"access.edges.52.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.52.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_53[] = {
    {"access.edges.53.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.53.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_54[] = {
    {"access.edges.54.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.54.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_55[] = {
    {"access.edges.55.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.55.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_56[] = {
    {"access.edges.56.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.56.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_57[] = {
    {"access.edges.57.0", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", 0},
    {"access.edges.57.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_58[] = {
    {"access.edges.58.0", "INSERT INTO t(x) VALUES(NULL)", 1, 1, "[]", 0},
    {"access.edges.58.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_59[] = {
    {"access.edges.59.0", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", 0},
    {"access.edges.59.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_60[] = {
    {"access.edges.60.0", "UPDATE t SET x=2", 1, 1, "[]", 0},
    {"access.edges.60.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_61[] = {
    {"access.edges.61.0", "UPDATE t SET x=NULL", 1, 1, "[]", 0},
    {"access.edges.61.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_62[] = {
    {"access.edges.62.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.62.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_63[] = {
    {"access.edges.63.0", "INSERT INTO t(x) VALUES(2)", 1, 1, "[]", 0},
    {"access.edges.63.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_64[] = {
    {"access.edges.64.0", "INSERT INTO t(x) VALUES(NULL)", 1, 1, "[]", 0},
    {"access.edges.64.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_65[] = {
    {"access.edges.65.0", "INSERT INTO t DEFAULT VALUES", 1, 1, "[]", 0},
    {"access.edges.65.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_66[] = {
    {"access.edges.66.0", "UPDATE t SET x=2", 1, 1, "[]", 0},
    {"access.edges.66.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_67[] = {
    {"access.edges.67.0", "UPDATE t SET x=NULL", 1, 1, "[]", 0},
    {"access.edges.67.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_68[] = {
    {"access.edges.68.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.68.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_69[] = {
    {"access.edges.69.0", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", 0},
    {"access.edges.69.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"2\"]]", 0},
};
static const Step edges_70[] = {
    {"access.edges.70.0", "INSERT INTO t(x) VALUES(NULL)", 0, 101, "[]", 1},
    {"access.edges.70.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_71[] = {
    {"access.edges.71.0", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.edges.71.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_72[] = {
    {"access.edges.72.0", "UPDATE t SET x=2", 0, 101, "[]", 0},
    {"access.edges.72.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"2\"]]", 0},
};
static const Step edges_73[] = {
    {"access.edges.73.0", "UPDATE t SET x=NULL", 0, 101, "[]", 1},
    {"access.edges.73.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_74[] = {
    {"access.edges.74.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.74.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_75[] = {
    {"access.edges.75.0", "DELETE FROM p WHERE x=1", 1, 1, "[]", 0},
    {"access.edges.75.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_76[] = {
    {"access.edges.76.0", "DELETE FROM p WHERE 0", 1, 1, "[]", 0},
    {"access.edges.76.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_77[] = {
    {"access.edges.77.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.77.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_78[] = {
    {"access.edges.78.0", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", 0},
    {"access.edges.78.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_79[] = {
    {"access.edges.79.0", "INSERT INTO t(x) VALUES(11)", 0, 101, "[]", 0},
    {"access.edges.79.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_80[] = {
    {"access.edges.80.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.80.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_81[] = {
    {"access.edges.81.0", "DELETE FROM p WHERE x=1", 1, 1, "[]", 0},
    {"access.edges.81.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_82[] = {
    {"access.edges.82.0", "DELETE FROM p WHERE 0", 1, 1, "[]", 0},
    {"access.edges.82.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_83[] = {
    {"access.edges.83.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.83.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_84[] = {
    {"access.edges.84.0", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", 0},
    {"access.edges.84.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_85[] = {
    {"access.edges.85.0", "INSERT INTO t(x) VALUES(11)", 0, 101, "[]", 0},
    {"access.edges.85.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_86[] = {
    {"access.edges.86.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.86.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_87[] = {
    {"access.edges.87.0", "DELETE FROM p WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.87.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_88[] = {
    {"access.edges.88.0", "DELETE FROM p WHERE 0", 0, 101, "[]", 0},
    {"access.edges.88.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_89[] = {
    {"access.edges.89.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.89.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_90[] = {
    {"access.edges.90.0", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", 0},
    {"access.edges.90.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_91[] = {
    {"access.edges.91.0", "INSERT INTO t(x) VALUES(11)", 0, 101, "[]", 0},
    {"access.edges.91.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_92[] = {
    {"access.edges.92.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.92.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_93[] = {
    {"access.edges.93.0", "SELECT y FROM t", 0, 101, "[[\"11\"]]", 1},
    {"access.edges.93.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_94[] = {
    {"access.edges.94.0", "SELECT y FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.94.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_95[] = {
    {"access.edges.95.0", "SELECT x FROM t WHERE y>0", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.95.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_96[] = {
    {"access.edges.96.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.96.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_97[] = {
    {"access.edges.97.0", "DELETE FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.97.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_98[] = {
    {"access.edges.98.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.98.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_99[] = {
    {"access.edges.99.0", "REINDEX", 0, 101, "[]", 1},
    {"access.edges.99.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_100[] = {
    {"access.edges.100.0", "SELECT y FROM t", 0, 101, "[[\"11\"]]", 1},
    {"access.edges.100.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_101[] = {
    {"access.edges.101.0", "SELECT y FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.101.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_102[] = {
    {"access.edges.102.0", "SELECT x FROM t WHERE y>0", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.102.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_103[] = {
    {"access.edges.103.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.103.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_104[] = {
    {"access.edges.104.0", "DELETE FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.104.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_105[] = {
    {"access.edges.105.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.105.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_106[] = {
    {"access.edges.106.0", "REINDEX", 0, 101, "[]", 1},
    {"access.edges.106.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_107[] = {
    {"access.edges.107.0", "SELECT y FROM t", 0, 101, "[[\"11\"]]", 1},
    {"access.edges.107.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_108[] = {
    {"access.edges.108.0", "SELECT y FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.108.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_109[] = {
    {"access.edges.109.0", "SELECT x FROM t WHERE y>0", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.109.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_110[] = {
    {"access.edges.110.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.110.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_111[] = {
    {"access.edges.111.0", "DELETE FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.111.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_112[] = {
    {"access.edges.112.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.112.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_113[] = {
    {"access.edges.113.0", "REINDEX", 0, 101, "[]", 1},
    {"access.edges.113.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_114[] = {
    {"access.edges.114.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 1},
    {"access.edges.114.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_115[] = {
    {"access.edges.115.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.115.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_116[] = {
    {"access.edges.116.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.116.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_117[] = {
    {"access.edges.117.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.117.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_118[] = {
    {"access.edges.118.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 2},
    {"access.edges.118.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_119[] = {
    {"access.edges.119.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 2},
    {"access.edges.119.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_120[] = {
    {"access.edges.120.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 1},
    {"access.edges.120.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_121[] = {
    {"access.edges.121.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.121.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_122[] = {
    {"access.edges.122.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.122.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_123[] = {
    {"access.edges.123.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.123.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_124[] = {
    {"access.edges.124.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 2},
    {"access.edges.124.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_125[] = {
    {"access.edges.125.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 2},
    {"access.edges.125.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_126[] = {
    {"access.edges.126.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 1},
    {"access.edges.126.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_127[] = {
    {"access.edges.127.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.127.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_128[] = {
    {"access.edges.128.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.128.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_129[] = {
    {"access.edges.129.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.129.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_130[] = {
    {"access.edges.130.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 2},
    {"access.edges.130.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_131[] = {
    {"access.edges.131.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 2},
    {"access.edges.131.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_132[] = {
    {"access.edges.132.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.132.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_133[] = {
    {"access.edges.133.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.133.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_134[] = {
    {"access.edges.134.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.134.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_135[] = {
    {"access.edges.135.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.135.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_136[] = {
    {"access.edges.136.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.136.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_137[] = {
    {"access.edges.137.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.137.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_138[] = {
    {"access.edges.138.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.138.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_139[] = {
    {"access.edges.139.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.139.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_140[] = {
    {"access.edges.140.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.140.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_141[] = {
    {"access.edges.141.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.141.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_142[] = {
    {"access.edges.142.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.142.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_143[] = {
    {"access.edges.143.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.143.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_144[] = {
    {"access.edges.144.0", "SELECT z FROM t", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.144.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_145[] = {
    {"access.edges.145.0", "SELECT z FROM t WHERE 0", 0, 101, "[]", 0},
    {"access.edges.145.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_146[] = {
    {"access.edges.146.0", "SELECT x FROM t", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.146.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_147[] = {
    {"access.edges.147.0", "DELETE FROM t WHERE x=1", 0, 101, "[]", 0},
    {"access.edges.147.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_148[] = {
    {"access.edges.148.0", "DELETE FROM t RETURNING x", 0, 101, "[[\"1\"]]", 0},
    {"access.edges.148.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_149[] = {
    {"access.edges.149.0", "DELETE FROM t RETURNING z", 0, 101, "[[\"12\"]]", 0},
    {"access.edges.149.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_150[] = {
    {"access.edges.150.0", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", 0},
    {"access.edges.150.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"2\"]]", 0},
};
static const Step edges_151[] = {
    {"access.edges.151.0", "INSERT INTO t(x) VALUES(NULL)", 0, 101, "[]", 1},
    {"access.edges.151.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_152[] = {
    {"access.edges.152.0", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.edges.152.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_153[] = {
    {"access.edges.153.0", "UPDATE t SET x=2", 0, 101, "[]", 0},
    {"access.edges.153.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"2\"]]", 0},
};
static const Step edges_154[] = {
    {"access.edges.154.0", "UPDATE t SET x=NULL", 0, 101, "[]", 1},
    {"access.edges.154.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_155[] = {
    {"access.edges.155.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.155.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_156[] = {
    {"access.edges.156.0", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", 0},
    {"access.edges.156.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"2\"]]", 0},
};
static const Step edges_157[] = {
    {"access.edges.157.0", "INSERT INTO t(x) VALUES(NULL)", 0, 101, "[]", 1},
    {"access.edges.157.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_158[] = {
    {"access.edges.158.0", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.edges.158.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_159[] = {
    {"access.edges.159.0", "UPDATE t SET x=2", 0, 101, "[]", 0},
    {"access.edges.159.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"2\"]]", 0},
};
static const Step edges_160[] = {
    {"access.edges.160.0", "UPDATE t SET x=NULL", 0, 101, "[]", 1},
    {"access.edges.160.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_161[] = {
    {"access.edges.161.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.161.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_162[] = {
    {"access.edges.162.0", "INSERT INTO t(x) VALUES(2)", 0, 101, "[]", 0},
    {"access.edges.162.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"2\"]]", 0},
};
static const Step edges_163[] = {
    {"access.edges.163.0", "INSERT INTO t(x) VALUES(NULL)", 0, 101, "[]", 1},
    {"access.edges.163.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_164[] = {
    {"access.edges.164.0", "INSERT INTO t DEFAULT VALUES", 0, 101, "[]", 1},
    {"access.edges.164.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_165[] = {
    {"access.edges.165.0", "UPDATE t SET x=2", 0, 101, "[]", 0},
    {"access.edges.165.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"2\"]]", 0},
};
static const Step edges_166[] = {
    {"access.edges.166.0", "UPDATE t SET x=NULL", 0, 101, "[]", 1},
    {"access.edges.166.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_167[] = {
    {"access.edges.167.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.167.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_168[] = {
    {"access.edges.168.0", "DELETE FROM p WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.168.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_169[] = {
    {"access.edges.169.0", "DELETE FROM p WHERE 0", 0, 101, "[]", 0},
    {"access.edges.169.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_170[] = {
    {"access.edges.170.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.170.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_171[] = {
    {"access.edges.171.0", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", 0},
    {"access.edges.171.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_172[] = {
    {"access.edges.172.0", "INSERT INTO t(x) VALUES(11)", 0, 101, "[]", 0},
    {"access.edges.172.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_173[] = {
    {"access.edges.173.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.173.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_174[] = {
    {"access.edges.174.0", "DELETE FROM p WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.174.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_175[] = {
    {"access.edges.175.0", "DELETE FROM p WHERE 0", 0, 101, "[]", 0},
    {"access.edges.175.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_176[] = {
    {"access.edges.176.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.176.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_177[] = {
    {"access.edges.177.0", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", 0},
    {"access.edges.177.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_178[] = {
    {"access.edges.178.0", "INSERT INTO t(x) VALUES(11)", 0, 101, "[]", 0},
    {"access.edges.178.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_179[] = {
    {"access.edges.179.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.179.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_180[] = {
    {"access.edges.180.0", "DELETE FROM p WHERE x=1", 0, 101, "[]", 1},
    {"access.edges.180.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"11\"]]", 0},
};
static const Step edges_181[] = {
    {"access.edges.181.0", "DELETE FROM p WHERE 0", 0, 101, "[]", 0},
    {"access.edges.181.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_182[] = {
    {"access.edges.182.0", "DELETE FROM t", 0, 101, "[]", 0},
    {"access.edges.182.1", "SELECT x FROM t ORDER BY x", 0, 101, "[]", 0},
};
static const Step edges_183[] = {
    {"access.edges.183.0", "SELECT * FROM t", 0, 101, "[[\"1\",\"0\"]]", 0},
    {"access.edges.183.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Step edges_184[] = {
    {"access.edges.184.0", "INSERT INTO t(x) VALUES(11)", 0, 101, "[]", 0},
    {"access.edges.184.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"],[\"11\"]]", 0},
};
static const Step edges_185[] = {
    {"access.edges.185.0", "UPDATE t SET z=2", 0, 101, "[]", 0},
    {"access.edges.185.1", "SELECT x FROM t ORDER BY x", 0, 101, "[[\"1\"]]", 0},
};
static const Scenario edges_scenarios[] = {
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_0, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_1, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_2, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_3, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_4, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_5, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_6, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_7, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_8, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_9, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_10, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_11, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_12, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_13, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_14, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_15, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_16, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_17, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_18, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_19, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_20, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_21, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_22, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_23, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_24, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_25, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_26, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_27, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_28, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_29, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_30, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_31, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_32, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_33, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_34, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_35, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_36, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_37, 2},
    {"CREATE TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_38, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_39, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_40, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_41, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_42, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_43, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_44, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_45, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_46, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_47, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_48, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_49, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_50, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_51, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_52, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_53, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_54, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_55, 2},
    {"CREATE TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_56, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_57, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_58, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_59, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_60, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_61, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_62, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_63, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_64, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_65, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_66, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_67, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_68, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_69, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_70, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_71, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_72, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_73, 2},
    {"CREATE TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_74, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_75, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_76, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_77, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_78, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_79, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_80, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_81, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_82, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_83, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_84, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_85, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_86, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_87, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_88, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_89, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_90, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_91, 2},
    {"PRAGMA foreign_keys=ON; CREATE TABLE p(x PRIMARY KEY); CREATE TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_92, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_93, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_94, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_95, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_96, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_97, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_98, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_99, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_100, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_101, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_102, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_103, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_104, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_105, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_106, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_107, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_108, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_109, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_110, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_111, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_112, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z DEFAULT 0); CREATE INDEX i ON t(y); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_113, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_114, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_115, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_116, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_117, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_118, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_119, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_120, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_121, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_122, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_123, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_124, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_125, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_126, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_127, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_128, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_129, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_130, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) VIRTUAL,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_131, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_132, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_133, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_134, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_135, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_136, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_137, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_138, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_139, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_140, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_141, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_142, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_143, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_144, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_145, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_146, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_147, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_148, 2},
    {"CREATE TEMP TABLE t(x,y AS(f(x)) STORED,z AS(y+1) VIRTUAL); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_149, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_150, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_151, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_152, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_153, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_154, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_155, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_156, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_157, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_158, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_159, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_160, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_161, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_162, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_163, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_164, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_165, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_166, 2},
    {"CREATE TEMP TABLE t(x DEFAULT(f(1)) NOT NULL ON CONFLICT REPLACE,z DEFAULT 0); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_167, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_168, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_169, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_170, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_171, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_172, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2048, 0, 1, -1, edges_173, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_174, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_175, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_176, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_177, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_178, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 526336, 1, 1, -1, edges_179, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_180, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_181, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_182, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_183, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_184, 2},
    {"PRAGMA foreign_keys=ON; CREATE TEMP TABLE p(x PRIMARY KEY); CREATE TEMP TABLE t(x DEFAULT(f(1)) REFERENCES p(x) ON DELETE SET DEFAULT,z DEFAULT 0); INSERT INTO p VALUES(1),(11); INSERT INTO t(x) VALUES(1)", 2099200, 0, 1, -1, edges_185, 2},
};

/* Independent process groups retain every reference observation exactly once. */
static const unsigned access_group_0[] = {0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63};
static const unsigned access_group_1[] = {64,65,66,67,68,69,70,71,72,73,74,75,76,77,78,79,80,81,82,83,84,85,86,87,88,89,90,91,92,93,94,95,96,97,98,99,100,101,102,103,104,105,106,107,108,109,110,111,112,113,114,115,116,117,118,119,120,121,122,123,124,125,126,127};
static const unsigned access_group_2[] = {0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44};
static const unsigned access_group_3[] = {45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63,64,65,66,67,68,69,70,71,72,73,74,75,76,77,78,79,80,81,82,83,84,85,86,87,88,89};
static const unsigned access_group_4[] = {90,91,92,93,94,95,96,97,98,99,100,101,102,103,104,105,106,107,108,109,110,111,112,113,114,115,116,117,118,119,120,121,122,123,124,125,126,127,128,129,130,131,132,133,134};
static const unsigned access_group_5[] = {135,136,137,138,139,140,141,142,143,144,145,146,147,148,149,150,151,152,153,154,155,156,157,158,159,160,161,162,163,164,165,166,167,168,169,170,171,172,173,174,175,176,177,178,179};
static const unsigned access_group_6[] = {180,181,182,183,184,185,186,187,188,189,190,191,192,193,194,195,196,197,198,199,200,201,202,203,204,205,206,207,208,209,210,211,212,213,214,215,216,217,218,219,220,221,222,223,224};
static const unsigned access_group_7[] = {225,226,227,228,229,230,231,232,233,234,235,236,237,238,239,240,241,242,243,244,245,246,247,248,249,250,251,252,253,254,255,256,257,258,259,260,261,262,263,264,265,266,267,268,269};
static const unsigned access_group_8[] = {0,1,2,3,4,5,6,7,8,9,10,11};
static const unsigned access_group_9[] = {0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,93,94,95,96,97,98,99,100,101,102,103,104,105,106,107,108,109,110,111,112,113};
static const unsigned access_group_10[] = {21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,114,115,116,117,118,119,120,121,122,123,124,125,126,127,128,129,130,131};
static const unsigned access_group_11[] = {39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,132,133,134,135,136,137,138,139,140,141,142,143,144,145,146,147,148,149};
static const unsigned access_group_12[] = {57,58,59,60,61,62,63,64,65,66,67,68,69,70,71,72,73,74,150,151,152,153,154,155,156,157,158,159,160,161,162,163,164,165,166,167};
static const unsigned access_group_13[] = {75,76,77,78,79,80,81,82,83,84,85,86,87,88,89,90,91,92,168,169,170,171,172,173,174,175,176,177,178,179,180,181,182,183,184,185};
static const AccessSuite access_suites[] = {
    {"origin", origin_scenarios, NULL, 128},
    {"cached", cached_scenarios, NULL, 270},
    {"reopen", reopen_scenarios, NULL, 12},
    {"edges", edges_scenarios, NULL, 186},
    {"origin-main", origin_scenarios, access_group_0, 64},
    {"origin-temp", origin_scenarios, access_group_1, 64},
    {"cached-stored", cached_scenarios, access_group_2, 45},
    {"cached-virtual", cached_scenarios, access_group_3, 45},
    {"cached-index", cached_scenarios, access_group_4, 45},
    {"cached-partial", cached_scenarios, access_group_5, 45},
    {"cached-check", cached_scenarios, access_group_6, 45},
    {"cached-default", cached_scenarios, access_group_7, 45},
    {"edges-virtual-index", edges_scenarios, access_group_9, 42},
    {"edges-virtual-chain", edges_scenarios, access_group_10, 36},
    {"edges-stored-chain", edges_scenarios, access_group_11, 36},
    {"edges-replace-default", edges_scenarios, access_group_12, 36},
    {"edges-fk-default", edges_scenarios, access_group_13, 36},
};
