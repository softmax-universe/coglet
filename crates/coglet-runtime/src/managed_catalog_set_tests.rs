use super::*;

fn unit(namespace: &str, family: &str) -> Value {
    let entry = format!("{namespace}.{family}");
    let op = format!("{namespace}.{family}_read");
    let resource = format!("{namespace}.{family}_resource");
    let input = format!("https://product.invalid/{namespace}/{family}#input");
    let output = format!("https://product.invalid/{namespace}/{family}#output");
    json!({"version":1,"namespace":namespace,
        "rules":{"input":{"op":"record","fields":[]},"output":{"op":"literal","value":family}},
        "schemas":{input.clone():"input",output.clone():"output"},
        "entries":{entry.clone():[resource.clone()]},
        "operations":{op:{"entry":entry,"direction":"read","input":input,"output":output,"resources":[resource],"single_owner":true}}})
}
fn record(artifact: &Value) -> Value {
    let raw = artifact.to_string();
    json!({"sha256":digest(raw.as_bytes()),"json":raw})
}
fn target(records: Value) -> Value {
    json!({"grant_generation":1,"delegation_generation":1,"trusted_extension_catalogs":records})
}
fn load(value: Value) -> Result<crate::TrustedExtensionCatalog> {
    serde_json::from_value::<TargetPin>(value)
        .map_err(|e| e.to_string())?
        .extension_catalog()
}

#[test]
fn managed_catalog_set_closed_shape_bounds_and_exact_pins() {
    let a = record(&unit("home", "camera"));
    assert!(load(target(json!([a.clone()]))).is_ok());
    for records in [
        Value::Null,
        json!({}),
        json!([]),
        json!(vec![a.clone(); 17]),
        json!([{}]),
        json!([{"json":1,"sha256":"x"}]),
    ] {
        assert!(load(target(records.clone())).is_err(), "{records}");
    }
    for singular in [Value::Null, a.clone()] {
        let mut both = target(json!([a.clone()]));
        both["trusted_extension_catalog"] = singular;
        assert!(load(both).is_err());
    }
    for field in ["contract_profile", "unknown"] {
        let mut changed = a.clone();
        changed[field] = json!("surface-0.2");
        assert!(load(target(json!([changed]))).is_err());
    }
    for mutation in 0..4 {
        let mut changed = a.clone();
        match mutation {
            0 => changed["json"] = json!(format!("{} ", a["json"].as_str().unwrap())),
            1 => changed["sha256"] = json!("0".repeat(64)),
            2 => changed["sha256"] = json!("bad"),
            3 => changed["sha256"] = json!(a["sha256"].as_str().unwrap().to_uppercase()),
            _ => unreachable!(),
        }
        assert!(
            load(target(json!([changed]))).is_err(),
            "mutation {mutation}"
        );
    }
    let mut unknown = target(json!([a.clone()]));
    for additional in [json!([]), json!([a.clone()])] {
        let mut extra = a.clone();
        extra["additional"] = additional;
        assert!(load(target(json!([extra]))).is_err());
    }
    unknown["catalogs"] = json!([]);
    assert!(load(unknown).is_err());
    assert!(serde_json::from_value::<TargetPin>(json!([1, 1])).is_err());
    // Every unit is validated under the one operator-selected profile. A pin
    // cannot override it, nor can an artifact import a mixed profile selector.
    let multi = unit("softmax", "camera")
        .to_string()
        .replace("softmax.camera", "softmax.app.camera");
    let mut v = target(json!([{"json":multi,"sha256":digest(multi.as_bytes())}]));
    assert!(load(v.clone()).is_err());
    v["contract_profile"] = json!("surface-0.2");
    assert!(load(v).is_ok());
    let catalogs = (0..16)
        .map(|i| record(&unit("home", &format!("c{i}"))))
        .collect::<Vec<_>>();
    assert!(load(target(json!(catalogs))).is_ok());
}

#[test]
fn managed_catalog_set_preserves_all_compose_collision_rules() {
    let a = unit("home", "camera");
    let b = unit("home", "airplay");
    assert!(load(target(json!([record(&a), record(&a)]))).is_err());
    // Local rule names may overlap and disjoint entries may share a namespace.
    assert!(load(target(json!([record(&a), record(&b)]))).is_ok());
    for kind in ["entries", "operations", "schemas", "resources"] {
        let mut overlap = b.clone();
        match kind {
            "entries" | "schemas" => {
                for (key, value) in a[kind].as_object().unwrap() {
                    overlap[kind][key] = value.clone();
                }
            }
            "operations" => {
                overlap["operations"] =
                    json!({"home.camera_read":b["operations"]["home.airplay_read"]})
            }
            "resources" => {
                overlap["entries"]["home.airplay"] = json!(["home.camera_resource"]);
                overlap["operations"]["home.airplay_read"]["resources"] =
                    json!(["home.camera_resource"]);
            }
            _ => unreachable!(),
        }
        // Each artifact is valid alone: this must test the composition seam.
        assert!(load(target(json!([record(&overlap)]))).is_ok(), "{kind}");
        assert!(
            load(target(json!([record(&a), record(&overlap)]))).is_err(),
            "{kind}"
        );
    }
    // Trusted-local Rust callers cannot bypass the cardinality/conflict checks.
    let mut pin = pin(Some(RAW));
    pin.trusted_extension_catalogs = Some(vec![]);
    assert!(pin.extension_catalog().is_err());
    pin.trusted_extension_catalogs = Some(vec![TrustedExtensionCatalogPin {
        json: RAW.into(),
        sha256: digest(RAW.as_bytes()),
        additional: Vec::new(),
    }]);
    assert!(pin.extension_catalog().is_err());
    let mut nested = pin.trusted_extension_catalog.take().unwrap();
    nested.additional = pin.trusted_extension_catalogs.take().unwrap();
    pin.trusted_extension_catalogs = Some(vec![nested]);
    assert!(pin.extension_catalog().is_err());
}

#[test]
fn managed_catalog_set_preserves_legacy_positional_targets() {
    for singular in [json!(null), json!([RAW, digest(RAW.as_bytes()), []])] {
        for len in 6..=8 {
            let mut fields = vec![
                json!("surface-0.1"),
                singular.clone(),
                json!(null),
                json!({}),
                json!(1),
                json!(1),
                json!(null),
                json!(null),
            ];
            fields.truncate(len);
            let pin: TargetPin = serde_json::from_value(json!(fields)).unwrap();
            assert!(pin.trusted_extension_catalogs.is_none());
            assert_eq!(pin.trusted_extension_catalog.is_some(), !singular.is_null());
            assert!(pin.extension_catalog().is_ok());
        }
    }
    assert!(
        serde_json::from_value::<TargetPin>(json!([
            "surface-0.1",
            null,
            null,
            {},
            1,
            1,
            null,
            null,
            []
        ]))
        .is_err(),
        "plural cannot acquire an unreviewed positional slot"
    );
}

#[test]
fn managed_catalog_set_legacy_length_driven_struct_decoder() {
    // Like compact non-self-describing formats, this decoder derives the
    // sequence length from deserialize_struct's supplied field inventory.
    struct LengthDriven(Vec<Value>);
    impl<'de> serde::Deserializer<'de> for LengthDriven {
        type Error = serde_json::Error;
        fn deserialize_any<V: serde::de::Visitor<'de>>(
            self,
            _: V,
        ) -> std::result::Result<V::Value, Self::Error> {
            Err(serde::de::Error::custom("struct decoder required"))
        }
        fn deserialize_struct<V: serde::de::Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            visitor: V,
        ) -> std::result::Result<V::Value, Self::Error> {
            assert_eq!(
                fields,
                [
                    "contract_profile",
                    "trusted_extension_catalog",
                    "gateway_origin",
                    "manage",
                    "grant_generation",
                    "delegation_generation",
                    "native_schedule",
                    "trace_archive"
                ]
            );
            visitor.visit_seq(serde::de::value::SeqDeserializer::new(
                self.0.into_iter().take(fields.len()),
            ))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes
            byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct
            map enum identifier ignored_any
        }
    }
    let fields = vec![
        json!("surface-0.1"),
        json!([RAW, digest(RAW.as_bytes()), []]),
        json!(null),
        json!({}),
        json!(1),
        json!(2),
        json!(null),
        json!(null),
    ];
    let pin = TargetPin::deserialize(LengthDriven(fields)).unwrap();
    assert_eq!(pin.grant_generation, 1);
    assert_eq!(pin.delegation_generation, 2);
    assert!(pin.trusted_extension_catalogs.is_none());
    assert!(pin.extension_catalog().is_ok());
}

#[test]
fn managed_catalog_set_preserves_legacy_ordinal_map_fields() {
    fn decode(fields: Vec<(u64, Value)>) -> std::result::Result<TargetPin, serde_json::Error> {
        TargetPin::deserialize(serde::de::value::MapDeserializer::new(fields.into_iter()))
    }
    let a = record(&unit("home", "camera"));
    for singular in [json!(null), json!([RAW, digest(RAW.as_bytes()), []])] {
        let pin = decode(vec![(1, singular), (4, json!(1)), (5, json!(2))]).unwrap();
        assert_eq!(pin.grant_generation, 1);
        assert_eq!(pin.delegation_generation, 2);
        assert!(pin.trusted_extension_catalogs.is_none());
        assert!(pin.extension_catalog().is_ok());
    }
    let pin = decode(vec![(4, json!(1)), (5, json!(2)), (8, json!([a.clone()]))]).unwrap();
    assert!(pin.extension_catalog().is_ok());
    assert!(decode(vec![(4, json!(1)), (4, json!(2)), (5, json!(1))]).is_err());
    assert!(
        decode(vec![
            (4, json!(1)),
            (5, json!(1)),
            (1, json!(null)),
            (8, json!([a]))
        ])
        .is_err()
    );
}

#[test]
fn managed_catalog_set_raw_json_rejects_duplicate_keys_and_sequence_records() {
    let a = record(&unit("home", "camera"));
    // Preserve main's legacy singular decoder, including its positional form;
    // only the new plural units require exact two-field objects.
    assert!(
        load(json!({"grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":[RAW,digest(RAW.as_bytes()),[]]}))
        .is_ok()
    );
    for duplicate in [
        "\"grant_generation\":1,\"grant_generation\":2".to_owned(),
        "\"contract_profile\":\"surface-0.1\",\"contract_profile\":\"surface-0.2\",\"grant_generation\":1".to_owned(),
        "\"trusted_extension_catalog\":null,\"trusted_extension_catalog\":null,\"grant_generation\":1".to_owned(),
        format!("\"trusted_extension_catalogs\":[{a}],\"trusted_extension_catalogs\":[{a}],\"grant_generation\":1"),
        format!("\"trusted_extension_catalogs\":[{{\"json\":{},\"json\":{},\"sha256\":{}}}],\"grant_generation\":1",a["json"],a["json"],a["sha256"]),
        format!("\"trusted_extension_catalogs\":[{{\"json\":{},\"sha256\":{},\"sha256\":{}}}],\"grant_generation\":1",a["json"],a["sha256"],a["sha256"]),
    ] {
        let raw = format!("{{{duplicate},\"delegation_generation\":1}}");
        assert!(serde_json::from_str::<TargetPin>(&raw).is_err(), "{raw}");
    }
    assert!(load(target(json!([[a["json"], a["sha256"]]]))).is_err());
    assert!(
        serde_json::from_value::<TargetPin>(json!([
            "surface-0.1",
            null,
            null,
            null,
            {},
            1,
            1,
            null,
            null
        ]))
        .is_err()
    );
    let first = crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        a["json"].as_str().unwrap().as_bytes(),
        a["sha256"].as_str().unwrap(),
        ContractProfile::Surface01,
    )
    .unwrap();
    let b = record(&unit("feature", "update"));
    let second = crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        b["json"].as_str().unwrap().as_bytes(),
        b["sha256"].as_str().unwrap(),
        ContractProfile::Surface02,
    )
    .unwrap();
    assert!(crate::TrustedExtensionCatalog::compose(vec![first, second]).is_err());
}

#[test]
fn managed_catalog_set_installed_service_resolves_both_namespaces_after_reopen() {
    for profile in [ContractProfile::Surface01, ContractProfile::Surface02] {
        let records = json!([
            record(&unit("home", "camera")),
            record(&unit("feature", "update"))
        ]);
        let mut value = target(records);
        value["contract_profile"] = json!(profile);
        let pin: TargetPin = serde_json::from_value(value).unwrap();
        let mut setup = setup();
        setup["contract_profile"] = json!(profile);
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .retain(|p, _| !p.starts_with("/data/"));
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("state.wal");
        let scope = ReceiptScope {
            actor: "local".into(),
            ticket: None,
            method: "hub.install".into(),
        };
        let identity = json!({"live_commit":"0".repeat(40),"config":{"trusted_extension_catalogs":pin.catalog_set_identity()}});
        let service = RuntimeService::open_for_install_with_catalog(
            &wal,
            &setup,
            8,
            pin.extension_catalog().unwrap(),
            (&identity, &"a".repeat(32), &scope),
            None,
            &|| Ok(1),
        )
        .unwrap();
        assert_eq!(service.managed_identity(), Some(&identity));
        for (op, expected) in [
            ("home.camera_read", "camera"),
            ("feature.update_read", "update"),
        ] {
            service.catalog.binding(op, "read").unwrap();
            service
                .catalog
                .check(op, "read", true, &json!(expected))
                .unwrap();
            assert!(
                service
                    .catalog
                    .check(op, "read", true, &json!("wrong"))
                    .is_err()
            );
        }
        drop(service);
        let reopened = RuntimeService::open_with_catalog_and_gateway_origin(
            &wal,
            &setup,
            8,
            pin.extension_catalog().unwrap(),
            None,
        )
        .unwrap();
        for (op, expected) in [
            ("home.camera_read", "camera"),
            ("feature.update_read", "update"),
        ] {
            reopened.catalog.binding(op, "read").unwrap();
            reopened
                .catalog
                .check(op, "read", true, &json!(expected))
                .unwrap();
        }
        assert_eq!(reopened.managed_identity(), Some(&identity));
    }
}
