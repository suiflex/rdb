//! Real-engine test: spins a MongoDB container, then exercises the driver.
//! Requires Docker. Ignored by default; run with
//! `cargo test -p rdb-driver-mongo -- --ignored`.

use rdb_core::conn::{ConnConfig, SslMode};
use rdb_core::driver::Driver;
use rdb_core::query::{MongoKind, MongoOp, Query};
use rdb_core::result::ResultSet;
use rdb_driver_mongo::MongoDriver;
use testcontainers::runners::AsyncRunner;
use testcontainers_modules::mongo::Mongo;

#[tokio::test]
#[ignore = "requires docker"]
async fn connect_insert_find_aggregate_schema_against_real_mongo() {
    let container = Mongo::default().start().await.unwrap();
    let host = container.get_host().await.unwrap().to_string();
    let port = container.get_host_port_ipv4(27017).await.unwrap();

    let cfg = ConnConfig {
        host,
        port,
        user: String::new(),
        database: Some("appdb".into()),
        password: None,
        sslmode: SslMode::Disable,
        params: None,
        ssh: None,
    };

    let driver = MongoDriver::connect(&cfg).await.unwrap();
    driver.ping().await.unwrap();

    for (name, age) in [("alice", 30), ("bob", 17)] {
        let inserted = driver
            .query(&Query::Mongo(Box::new(MongoOp {
                collection: "users".into(),
                database: None,
                limit: None,
                skip: None,
                sort: None,
                kind: MongoKind::Insert(serde_json::json!({ "name": name, "age": age })),
            })))
            .await
            .unwrap();
        assert!(matches!(inserted, ResultSet::Affected(1)));
    }

    let found = driver
        .query(&Query::Mongo(Box::new(MongoOp {
            collection: "users".into(),
            database: None,
            limit: None,
            skip: None,
            sort: None,
            kind: MongoKind::Find(serde_json::json!({ "age": { "$gte": 18 } })),
        })))
        .await
        .unwrap();
    match found {
        ResultSet::Documents(docs) => {
            assert_eq!(docs.len(), 1);
            assert_eq!(docs[0]["name"], serde_json::json!("alice"));
        }
        other => panic!("expected Documents, got {other:?}"),
    }

    let agg = driver
        .query(&Query::Mongo(Box::new(MongoOp {
            collection: "users".into(),
            database: None,
            limit: None,
            skip: None,
            sort: None,
            kind: MongoKind::Aggregate(vec![
                serde_json::json!({ "$group": { "_id": null, "total": { "$sum": 1 } } }),
            ]),
        })))
        .await
        .unwrap();
    match agg {
        ResultSet::Documents(docs) => {
            assert_eq!(docs.len(), 1);
            assert_eq!(docs[0]["total"], serde_json::json!(2));
        }
        other => panic!("expected Documents, got {other:?}"),
    }

    // schema() is lazy: databases only, no eager collection listing.
    let schema = driver.schema().await.unwrap();
    assert!(
        schema.databases.iter().any(|d| d.name == "appdb"),
        "schema should list the appdb database"
    );
    // Collections are fetched per database on demand.
    let containers = driver.containers("appdb").await.unwrap();
    assert!(
        containers.iter().any(|c| c.name == "users"),
        "appdb should contain the users collection"
    );

    assert!(driver.query(&Query::Sql("SELECT 1".into())).await.is_err());

    driver.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires docker"]
async fn list_and_update_indexes_against_real_mongo() {
    use mongodb::bson::{doc, Document};
    use testcontainers::ImageExt;

    // prepareUnique needs 6.0+; the module's default image is 5.0.
    let container = Mongo::default().with_tag("7.0").start().await.unwrap();
    let host = container.get_host().await.unwrap().to_string();
    let port = container.get_host_port_ipv4(27017).await.unwrap();
    let client = mongodb::Client::with_uri_str(format!("mongodb://{host}:{port}"))
        .await
        .unwrap();
    let coll = client.database("appdb").collection::<Document>("items");
    coll.insert_many([doc! { "sku": 1 }, doc! { "sku": 1 }])
        .await
        .unwrap();
    coll.create_index(
        mongodb::IndexModel::builder()
            .keys(doc! { "sku": 1 })
            .build(),
    )
    .await
    .unwrap();

    let cfg = ConnConfig {
        host,
        port,
        user: String::new(),
        database: Some("appdb".into()),
        password: None,
        sslmode: SslMode::Disable,
        params: None,
        ssh: None,
    };
    let driver = MongoDriver::connect(&cfg).await.unwrap();
    let run = |kind| {
        Query::Mongo(Box::new(MongoOp {
            collection: "items".into(),
            database: None,
            limit: None,
            skip: None,
            sort: None,
            kind,
        }))
    };
    let docs = |result| match result {
        ResultSet::Documents(docs) => docs,
        other => panic!("expected Documents, got {other:?}"),
    };

    let names = docs(driver.query(&run(MongoKind::ListIndexNames)).await.unwrap());
    assert_eq!(
        names,
        vec![
            serde_json::json!({ "name": "_id_" }),
            serde_json::json!({ "name": "sku_1" })
        ]
    );

    let hidden = docs(
        driver
            .query(&run(MongoKind::UpdateIndex(
                serde_json::json!({ "name": "sku_1", "hidden": true }),
            )))
            .await
            .unwrap(),
    );
    assert_eq!(hidden[0]["hidden_new"], serde_json::json!(true));

    driver
        .query(&run(MongoKind::UpdateIndex(
            serde_json::json!({ "name": "sku_1", "prepareUnique": true }),
        )))
        .await
        .unwrap();
    // Duplicate skus: the server refuses the conversion and nothing changes.
    assert!(driver
        .query(&run(MongoKind::UpdateIndex(
            serde_json::json!({ "name": "sku_1", "unique": true }),
        )))
        .await
        .is_err());

    driver.close().await.unwrap();
}
