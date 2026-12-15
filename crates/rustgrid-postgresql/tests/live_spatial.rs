//! Live PostgreSQL/PostGIS spatial decoding test. Ignored by default: set `RUSTGRID_PG_*` (see
//! `live_postgresql.rs`) and run `cargo test -p rustgrid-postgresql --test live_spatial -- --ignored`.

use rustgrid_core::spatial::parse_wkt;
use rustgrid_core::{CellValue, ConnectionConfig, Driver, DriverId, PageRequest};

fn env(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

fn config() -> ConnectionConfig {
    ConnectionConfig {
        driver: DriverId::new("postgresql"),
        host: env("RUSTGRID_PG_HOST", "localhost"),
        port: env("RUSTGRID_PG_PORT", "5432")
            .parse()
            .expect("RUSTGRID_PG_PORT must be a number"),
        username: env("RUSTGRID_PG_USER", "postgres"),
        password: Some(env("RUSTGRID_PG_PASSWORD", "")),
        database: Some(env("RUSTGRID_PG_DATABASE", "postgres")),
        options: Default::default(),
        settings: Default::default(),
    }
}

fn assert_geometry(cell: &CellValue, expected_wkt: &str, expected_srid: Option<u32>) {
    let (wkt, srid) = cell
        .as_geometry()
        .unwrap_or_else(|| panic!("cell should be decoded geometry: {cell:?}"));
    assert_eq!(srid, expected_srid, "SRID mismatch for {wkt}");
    let expected = parse_wkt(expected_wkt).expect("valid expected WKT");
    let actual = parse_wkt(wkt).unwrap_or_else(|| panic!("decoded WKT does not parse: {wkt}"));
    assert_eq!(actual.kind, expected.kind, "geometry mismatch: {wkt}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a live PostgreSQL with PostGIS (RUSTGRID_PG_*)"]
async fn decodes_postgis_geometry_and_geography_as_wkt() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = rustgrid_postgresql::PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    if connection
        .execute_query(Some(&database), "CREATE EXTENSION IF NOT EXISTS postgis")
        .await
        .is_err()
    {
        eprintln!("PostGIS is not available on this server; skipping");
        connection.close().await.expect("close");
        return;
    }
    let table = "public.rustgrid_live_spatial";
    let _ = connection
        .execute_query(
            Some(&database),
            &format!("DROP TABLE IF EXISTS {table} CASCADE"),
        )
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE TABLE {table} (\
                    id serial PRIMARY KEY, \
                    geom geometry, \
                    geog geography(Point,4326), \
                    note text)"
            ),
        )
        .await
        .expect("create table");
    connection
        .execute_query(
            Some(&database),
            &format!(
                "INSERT INTO {table} (geom, geog, note) VALUES \
                 (ST_GeomFromEWKT('SRID=4326;POINT(116.3974 39.9087)'), \
                  ST_GeogFromText('SRID=4326;POINT(121.49 31.24)'), 'point'), \
                 (ST_GeomFromEWKT('SRID=4326;LINESTRING(0 0,1 1,2 0)'), NULL, 'line'), \
                 (ST_GeomFromEWKT('SRID=4326;POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1))'), NULL, 'polygon'), \
                 (ST_GeomFromEWKT('SRID=4326;MULTIPOINT((1 2),(3 4))'), NULL, 'multipoint'), \
                 (ST_GeomFromEWKT('SRID=4326;MULTILINESTRING((0 0,1 1),(2 2,3 3))'), NULL, 'multiline'), \
                 (ST_GeomFromEWKT('SRID=4326;MULTIPOLYGON(((0 0,1 0,1 1,0 0)),((2 2,3 2,3 3,2 2)))'), NULL, 'multipolygon'), \
                 (ST_GeomFromEWKT('SRID=4326;GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))'), NULL, 'collection'), \
                 (ST_GeomFromEWKT('SRID=4326;POINT Z (1 2 3)'), NULL, 'pointz'), \
                 (NULL, NULL, 'null')"
            ),
        )
        .await
        .expect("insert rows");

    let page = connection
        .fetch_page(&database, table, PageRequest::new(0, 100))
        .await
        .expect("fetch page");
    assert_eq!(page.rows.len(), 9);
    let expected = [
        ("POINT(116.3974 39.9087)", Some(4326)),
        ("LINESTRING(0 0,1 1,2 0)", Some(4326)),
        (
            "POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1))",
            Some(4326),
        ),
        ("MULTIPOINT((1 2),(3 4))", Some(4326)),
        ("MULTILINESTRING((0 0,1 1),(2 2,3 3))", Some(4326)),
        (
            "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),((2 2,3 2,3 3,2 2)))",
            Some(4326),
        ),
        (
            "GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))",
            Some(4326),
        ),
        ("POINT Z (1 2 3)", Some(4326)),
    ];
    for (index, (wkt, srid)) in expected.iter().enumerate() {
        assert_geometry(&page.rows[index][1], wkt, *srid);
    }
    assert!(matches!(page.rows[8][1], CellValue::Null));
    assert_geometry(&page.rows[0][2], "POINT(121.49 31.24)", Some(4326));

    // Query editor path (text protocol): geometry/geography columns project as hex EWKB text.
    let result = connection
        .execute_query(
            Some(&database),
            &format!("SELECT id, geom, geog FROM {table} ORDER BY id"),
        )
        .await
        .expect("select geometry");

    for (index, (wkt, srid)) in expected.iter().enumerate() {
        assert_geometry(&result.rows[index][1], wkt, *srid);
    }
    assert_geometry(&result.rows[0][2], "POINT(121.49 31.24)", Some(4326));

    let _ = connection
        .execute_query(
            Some(&database),
            &format!("DROP TABLE IF EXISTS {table} CASCADE"),
        )
        .await;
    connection.close().await.expect("close");
}
