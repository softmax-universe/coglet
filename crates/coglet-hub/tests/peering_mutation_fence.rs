//! Trusted-local setter contract only. Synthetic publication; NOT private,
//! provider or installed transport qualification (see peering_publication).
use coglet_hub::{
    Error, Store,
    peering::{
        ActorOwnerBinding, AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin,
        PrivateClassification,
    },
};
use coglet_proto::authority::Authority;
use serde_json::Value;

struct Fixture {
    _root: tempfile::TempDir,
    path: std::path::PathBuf,
    store: Store,
    link: PeerLinkPin,
    route: PeerRoutePin,
    origin: OriginBinding,
    owner: ActorOwnerBinding,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        let store = Store::open(&path).unwrap();
        let link = PeerLinkPin {
            household: "22".repeat(16),
            local_router: format!("hub:{}", "11".repeat(32)),
            remote_router: format!("hub:{}", "44".repeat(32)),
            attending: format!("hub:{}", "11".repeat(32)),
        };
        let route = PeerRoutePin {
            household: link.household.clone(),
            sender: link.remote_router.clone(),
            receiver: link.local_router.clone(),
            origin: format!("coglet:{}", "55".repeat(32)),
            target: format!("coglet:{}", "66".repeat(32)),
            capability: "home.query".into(),
        };
        let origin = OriginBinding {
            sender: route.sender.clone(),
            origin: route.origin.clone(),
            actor: "33".repeat(32),
            ticket: None,
        };
        let owner = ActorOwnerBinding {
            actor: origin.actor.clone(),
            owner: route.target.clone(),
            source: format!("surface:{}", "77".repeat(32)),
            epoch: 1,
        };
        Self {
            _root: root,
            path,
            store,
            link,
            route,
            origin,
            owner,
        }
    }
    fn mutate(&mut self, method: &str) -> coglet_hub::Result<()> {
        match method {
            "pin_link" => self.store.peering_pin_link(&self.link),
            "revoke_link" => self.store.peering_revoke_link(
                &self.link.household,
                &self.link.local_router,
                &self.link.remote_router,
            ),
            "pin_route" => self.store.peering_pin_route(&self.route),
            "pin_origin" => self.store.peering_pin_origin_binding(&self.origin),
            "revoke_origin" => self.store.peering_revoke_origin_binding(&self.origin),
            "grant_layer" => self.store.peering_set_layer_grant(
                AuthorityLayer::ALL[0],
                &self.route.capability,
                true,
            ),
            "revoke_layer" => self.store.peering_set_layer_grant(
                AuthorityLayer::ALL[0],
                &self.route.capability,
                false,
            ),
            "public" => self
                .store
                .peering_set_private_classification(&self.route, &PrivateClassification::Public),
            "mixed" => self.store.peering_set_private_classification(
                &self.route,
                &PrivateClassification::MixedOrUnclassifiable,
            ),
            "owner" => self
                .store
                .peering_set_actor_owner_binding(&self.owner, true),
            "kill" => self.store.peering_latch_local_kill().map(|_| ()),
            "reset" => self.store.peering_reset_local_kill().map(|_| ()),
            _ => unreachable!(),
        }
    }
    fn snapshot(&self) -> Value {
        let db = rusqlite::Connection::open(&self.path).unwrap();
        let mut result = serde_json::Map::new();
        for table in [
            "peering_links",
            "peering_routes",
            "peering_origin_bindings",
            "peering_policy_layers",
            "peering_private_records",
            "peering_actor_owners",
            "peering_kill_state",
            "audit",
        ] {
            let mut stmt = db
                .prepare(&format!("SELECT * FROM {table} ORDER BY 1,2"))
                .unwrap();
            let n = stmt.column_count();
            let rows: Vec<Vec<String>> = stmt
                .query_map([], |r| {
                    (0..n).map(|i| Ok(format!("{:?}", r.get_ref(i)?))).collect()
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            result.insert(table.into(), serde_json::to_value(rows).unwrap());
        }
        Value::Object(result)
    }
}
const METHODS: [&str; 12] = [
    "pin_link",
    "revoke_link",
    "pin_route",
    "pin_origin",
    "revoke_origin",
    "grant_layer",
    "revoke_layer",
    "public",
    "mixed",
    "owner",
    "kill",
    "reset",
];

#[test]
fn peering_setters_refuse_live_custody_without_effect_or_success_audit() {
    for method in METHODS {
        let mut f = Fixture::new();
        // Includes old Store handles opened BEFORE Authority initialized its registry.
        f.mutate("pin_link").unwrap();
        f.mutate("pin_route").unwrap();
        f.mutate("pin_origin").unwrap();
        f.mutate("grant_layer").unwrap();
        let authority = Authority::open(&f.path).unwrap();
        let publication = authority
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .unwrap();
        let before = f.snapshot();
        assert!(
            matches!(f.mutate(method), Err(Error::Unavailable)),
            "live {method} must not return mutation success"
        );
        assert_eq!(
            f.snapshot(),
            before,
            "refusal must roll back effect/audit: {method}"
        );
        let extra_owner = publication.clone();
        drop(publication);
        assert!(
            matches!(f.mutate(method), Err(Error::Unavailable)),
            "last owner, not first drop: {method}"
        );
        drop(extra_owner); // synchronous test: no runtime, retirement persists now
        f.mutate(method)
            .unwrap_or_else(|e| panic!("retired {method}: {e:?}"));
    }
}

#[test]
fn peering_setter_missing_publication_registry_in_authority_store_fails_closed() {
    for table in [
        "proto_publications",
        "proto_publication_drains",
        "proto_peers",
        "proto_grants",
        "proto_scopes",
        "proto_ended_tickets",
        "proto_delegations",
        "proto_invites",
        "proto_operator_windows",
    ] {
        let mut f = Fixture::new();
        Authority::open(&f.path).unwrap();
        let db = rusqlite::Connection::open(&f.path).unwrap();
        db.execute_batch(&format!("DROP TABLE {table}")).unwrap();
        let before = f.snapshot();
        assert!(
            f.mutate("kill").is_err(),
            "partial Authority schema missing {table} is not custody-only startup"
        );
        assert_eq!(f.snapshot(), before, "missing {table}");
    }
}

#[test]
fn peering_custody_only_partial_schema_is_not_pristine() {
    for table in ["proto_publications", "proto_publication_drains"] {
        let mut f = Fixture::new();
        let db = rusqlite::Connection::open(&f.path).unwrap();
        db.execute_batch(&format!("DROP TABLE {table}")).unwrap();
        let before = f.snapshot();
        assert!(f.mutate("kill").is_err(), "missing {table}");
        assert_eq!(f.snapshot(), before);
    }
    let mut f = Fixture::new();
    rusqlite::Connection::open(&f.path)
        .unwrap()
        .execute_batch("CREATE TABLE proto_incomplete_owner(id TEXT)")
        .unwrap();
    let before = f.snapshot();
    assert!(f.mutate("kill").is_err());
    assert_eq!(f.snapshot(), before);
}

#[test]
fn peering_setters_without_authority_registry_keep_pristine_store_support() {
    let mut f = Fixture::new();
    for method in METHODS {
        f.mutate(method)
            .unwrap_or_else(|e| panic!("pristine {method}: {e:?}"));
    }
}
