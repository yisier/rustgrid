//! Live ClickHouse geo-type decoding test. Ignored by default: set `RUSTGRID_CLICKHOUSE_*` (see
//! `live_clickhouse.rs`) and run `cargo test -p rustgrid-clickhouse --test live_spatial -- --ignored`.

use rustgrid_clickhouse::ClickHouseDriver;
use rustgrid_core::spatial::parse_wkt;
use rustgrid_core::{CellValue, ConnectionConfig, Driver, DriverId, PageRequest};

fn env(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

fn config() -> ConnectionConfig {
    ConnectionConfig {
        driver: DriverId::new("clickhouse"),
        host: env("RUSTGRID_CLICKHOUSE_HOST", "localhost"),
        port: env("RUSTGRID_CLICKHOUSE_PORT", "8123")
            .parse()
            .expect("RUSTGRID_CLICKHOUSE_PORT must be a number"),
        username: env("RUSTGRID_CLICKHOUSE_USER", "default"),
        password: Some(env("RUSTGRID_CLICKHOUSE_PASSWORD", "")),
        database: Some(env("RUSTGRID_CLICKHOUSE_DATABASE", "default")),
        options: Default::default(),
        settings: Default::default(),
    }
}

fn assert_geometry(cell: &CellValue, expected_wkt: &str) {
    let (wkt, srid) = cell.as_geometry().expect("cell should be decoded geometry");
    assert_eq!(srid, None);
    let expected = parse_wkt(expected_wkt).expect("valid expected WKT");
    let actual = parse_wkt(wkt).unwrap_or_else(|| panic!("decoded WKT does not parse: {wkt}"));
    assert_eq!(actual.kind, expected.kind, "geometry mismatch: {wkt}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a live ClickHouse (RUSTGRID_CLICKHOUSE_*)"]
async fn decodes_clickhouse_geo_types_as_wkt() {
    let config = config();
    let connection = ClickHouseDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let database = "default";
    let table = "rustgrid_live_spatial_ch";
    let _ = connection
        .execute_query(Some(database), &format!("DROP TABLE IF EXISTS {table}"))
        .await;
    connection
        .execute_query(
            Some(database),
            &format!(
                "CREATE TABLE {table} (\
                    id UInt32, \
                    pt Point, \
                    rg Ring, \
                    pg Polygon, \
                    mpg MultiPolygon) ENGINE = Memory"
            ),
        )
        .await
        .expect("create basic geo table");
    connection
        .execute_query(
            Some(database),
            &format!(
                "INSERT INTO {table} VALUES (\
                    1, \
                    (116.3974, 39.9087), \
                    [(1, 2), (3, 4)], \
                    [[(116.38, 39.9), (116.42, 39.9), (116.42, 39.94), (116.38, 39.9)]], \
                    [[[(116.3, 39.9), (116.32, 39.9), (116.32, 39.92), (116.3, 39.9)]]])"
            ),
        )
        .await
        .expect("insert basic geo row");

    let page = connection
        .fetch_page(database, table, PageRequest::new(0, 10))
        .await
        .expect("fetch page");
    assert_eq!(page.rows.len(), 1);
    let row = &page.rows[0];
    assert_geometry(&row[1], "POINT(116.3974 39.9087)");
    assert_geometry(&row[2], "LINESTRING(1 2,3 4)");
    assert_eq!(
        parse_wkt(&row[3].as_display()).unwrap().kind,
        parse_wkt("POLYGON((116.38 39.9,116.42 39.9,116.42 39.94,116.38 39.9))")
            .unwrap()
            .kind
    );
    assert_eq!(
        parse_wkt(&row[4].as_display()).unwrap().kind,
        parse_wkt("MULTIPOLYGON(((116.3 39.9,116.32 39.9,116.32 39.92,116.3 39.9)))")
            .unwrap()
            .kind
    );

    let result = connection
        .execute_query(Some(database), &format!("SELECT * FROM {table}"))
        .await
        .expect("select geometry");
    assert_eq!(result.rows.len(), 1);
    assert_geometry(&result.rows[0][1], "POINT(116.3974 39.9087)");

    let _ = connection
        .execute_query(Some(database), &format!("DROP TABLE IF EXISTS {table}"))
        .await;

    // LineString / MultiPoint / MultiLineString exist only in newer ClickHouse releases.
    let extended = "rustgrid_live_spatial_ch_ext";
    let _ = connection
        .execute_query(Some(database), &format!("DROP TABLE IF EXISTS {extended}"))
        .await;
    if connection
        .execute_query(
            Some(database),
            &format!(
                "CREATE TABLE {extended} (\
                    id UInt32, \
                    ln LineString, \
                    mp MultiPoint, \
                    ml MultiLineString) ENGINE = Memory"
            ),
        )
        .await
        .is_ok()
    {
        connection
            .execute_query(
                Some(database),
                &format!(
                    "INSERT INTO {extended} VALUES (\
                        1, \
                        [(116.38, 39.9), (116.42, 39.94)], \
                        [(116.3, 39.9), (116.4, 39.95)], \
                        [[(116.3, 39.9), (116.33, 39.92)], [(116.4, 39.9), (116.45, 39.94)]])"
                ),
            )
            .await
            .expect("insert extended geo row");
        let page = connection
            .fetch_page(database, extended, PageRequest::new(0, 10))
            .await
            .expect("fetch extended page");
        assert_geometry(&page.rows[0][1], "LINESTRING(116.38 39.9,116.42 39.94)");
        assert_geometry(&page.rows[0][2], "MULTIPOINT((116.3 39.9),(116.4 39.95))");
        assert_eq!(
            parse_wkt(&page.rows[0][3].as_display()).unwrap().kind,
            parse_wkt("MULTILINESTRING((116.3 39.9,116.33 39.92),(116.4 39.9,116.45 39.94))")
                .unwrap()
                .kind
        );
        let _ = connection
            .execute_query(Some(database), &format!("DROP TABLE IF EXISTS {extended}"))
            .await;
    }

    connection.close().await.expect("close");
}
