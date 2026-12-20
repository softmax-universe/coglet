//! Operator-local device, target, and catalog pins.
use super::*;

/// Local operator pins. Private keys never belong here.
#[derive(Clone, Debug)]
pub struct DeviceConfig {
    pub hub: EndpointId,
    pub device: EndpointId,
    pub wal_root: PathBuf,
    pub quarantine: PathBuf,
    pub catalog: Value,
    pub grants: Value,
    pub kill_switch: Option<PathBuf>,
    pub targets: BTreeMap<String, TargetPin>,
    pub adapter: Option<AdapterConfig>,
    /// ADR-0033 opt-in producer profile. `None` keeps legacy behavior: no local
    /// endpoint, no output gate. Never provisioned remotely.
    pub profile: Option<ProducerProfile>,
}

#[derive(Clone, Debug)]
pub struct TargetPin {
    /// Immutable trusted-local contract selection; never inferred from code or WAL.
    pub contract_profile: crate::ContractProfile,
    /// Reviewed local schema bytes, never capability advertisements.
    pub trusted_extension_catalog: Option<TrustedExtensionCatalogPin>,
    /// Ordered exact local artifacts for this same managed WAL; at most 16.
    pub trusted_extension_catalogs: Option<Vec<TrustedExtensionCatalogPin>>,
    pub gateway_origin: Option<crate::GatewayOriginPin>,
    pub manage: ManageLimits,
    pub grant_generation: u64,
    pub delegation_generation: u64,
    pub native_schedule: Option<Value>,
    /// Trusted-local receipt seam (no hub RPC): after a debug step leaves the
    /// target at a quiescent boundary, its complete trace archive is written
    /// here as `<sha256>.trace.json` (private dir, atomic, content-addressed).
    /// A committed step whose publication crashed or failed is republished from
    /// durable state on restart or the next request (original-ID retry), with no
    /// guest step or provider call.
    /// Absent by default: nothing is exported without operator configuration.
    pub trace_archive: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetPinFields {
    #[serde(default)]
    contract_profile: crate::ContractProfile,
    // The outer Option records field presence, including explicit null.
    #[serde(default, deserialize_with = "catalog_presence")]
    trusted_extension_catalog: Option<Option<TrustedExtensionCatalogPin>>,
    #[serde(default)]
    gateway_origin: Option<crate::GatewayOriginPin>,
    #[serde(default)]
    manage: ManageLimits,
    grant_generation: u64,
    delegation_generation: u64,
    #[serde(default)]
    native_schedule: Option<Value>,
    #[serde(default)]
    trace_archive: Option<PathBuf>,
    // Append after the original eight fields to retain legacy field ordinals.
    #[serde(default, deserialize_with = "catalog_set")]
    trusted_extension_catalogs: Option<Vec<TrustedExtensionCatalogPin>>,
}

// Retain the original positional layout without adding a plural slot. The
// operator's new catalog-set form is available only in closed JSON objects.
#[derive(Deserialize)]
#[serde(remote = "TargetPin")]
struct LegacyTargetPinFields {
    #[serde(default)]
    contract_profile: crate::ContractProfile,
    #[serde(default)]
    trusted_extension_catalog: Option<TrustedExtensionCatalogPin>,
    #[serde(skip)]
    trusted_extension_catalogs: Option<Vec<TrustedExtensionCatalogPin>>,
    #[serde(default)]
    gateway_origin: Option<crate::GatewayOriginPin>,
    #[serde(default)]
    manage: ManageLimits,
    grant_generation: u64,
    delegation_generation: u64,
    #[serde(default)]
    native_schedule: Option<Value>,
    #[serde(default)]
    trace_archive: Option<PathBuf>,
}

/// Closed operator-local record; the hash covers exact UTF-8 bytes.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedExtensionCatalogPin {
    pub json: String,
    pub sha256: String,
    /// Optional explicit flat composition. Every artifact keeps its own exact
    /// authenticated operation pin. This installs schemas, never any grants.
    #[serde(default)]
    pub additional: Vec<TrustedExtensionCatalogPin>,
}

#[derive(Deserialize)]
#[serde(remote = "TrustedExtensionCatalogPin", deny_unknown_fields)]
struct ExactPinFields {
    json: String,
    sha256: String,
    #[serde(skip)]
    additional: Vec<TrustedExtensionCatalogPin>,
}

struct ExactPin(TrustedExtensionCatalogPin);
impl<'de> Deserialize<'de> for ExactPin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        catalog_pin(d).map(Self)
    }
}

fn catalog_pin<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<TrustedExtensionCatalogPin, D::Error> {
    struct Object;
    impl<'de> serde::de::Visitor<'de> for Object {
        type Value = TrustedExtensionCatalogPin;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a catalog pin object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            ExactPinFields::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object)
}

impl TargetPin {
    pub(super) fn extension_catalog(&self) -> Result<crate::TrustedExtensionCatalog> {
        if let Some(pins) = &self.trusted_extension_catalogs {
            if self.trusted_extension_catalog.is_some()
                || pins.is_empty()
                || pins.len() > 16
                || pins.iter().any(|p| !p.additional.is_empty())
            {
                return Err("invalid managed trusted extension catalog set".into());
            }
            return crate::TrustedExtensionCatalog::compose(
                pins.iter()
                    .map(|pin| {
                        crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
                            pin.json.as_bytes(),
                            &pin.sha256,
                            self.contract_profile,
                        )
                    })
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        match &self.trusted_extension_catalog {
            Some(pin) => {
                if pin.additional.len() > 7
                    || pin.additional.iter().any(|p| !p.additional.is_empty())
                {
                    return Err(
                        "invalid_argument: catalog composition must be flat and bounded".into(),
                    );
                }
                let catalogs = std::iter::once(pin)
                    .chain(pin.additional.iter())
                    .map(|p| {
                        crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
                            p.json.as_bytes(),
                            &p.sha256,
                            self.contract_profile,
                        )
                    })
                    .collect::<Result<Vec<_>>>()?;
                crate::TrustedExtensionCatalog::compose(catalogs)
            }
            None => Ok(crate::TrustedExtensionCatalog::without_artifact(
                self.contract_profile,
            )),
        }
    }
}

impl TargetPin {
    // compose canonicalizes unit order; managed source custody also binds the
    // operator's ordered pins. Exact bytes are authenticated by each digest.
    pub(super) fn catalog_set_identity(&self) -> Value {
        self.trusted_extension_catalogs
            .as_ref()
            .map_or(Value::Null, |pins| {
                json!({"profile":self.contract_profile,
                "pins":pins.iter().map(|pin| &pin.sha256).collect::<Vec<_>>()})
            })
    }
}

impl<'de> Deserialize<'de> for TargetPin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = TargetPin;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a target pin object")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                seq: A,
            ) -> std::result::Result<TargetPin, A::Error> {
                LegacyTargetPinFields::deserialize(serde::de::value::SeqAccessDeserializer::new(
                    seq,
                ))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<TargetPin, A::Error> {
                // No Value intermediary: the derived decoder retains duplicate
                // field detection and legacy string/byte/ordinal identifiers.
                let fields = TargetPinFields::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )?;
                if fields.trusted_extension_catalog.is_some()
                    && fields.trusted_extension_catalogs.is_some()
                {
                    return Err(serde::de::Error::custom(
                        "singular and plural catalogs are mutually exclusive",
                    ));
                }
                Ok(TargetPin {
                    contract_profile: fields.contract_profile,
                    trusted_extension_catalog: fields.trusted_extension_catalog.flatten(),
                    trusted_extension_catalogs: fields.trusted_extension_catalogs,
                    gateway_origin: fields.gateway_origin,
                    manage: fields.manage,
                    grant_generation: fields.grant_generation,
                    delegation_generation: fields.delegation_generation,
                    native_schedule: fields.native_schedule,
                    trace_archive: fields.trace_archive,
                })
            }
        }
        d.deserialize_struct(
            "TargetPin",
            &[
                "contract_profile",
                "trusted_extension_catalog",
                "gateway_origin",
                "manage",
                "grant_generation",
                "delegation_generation",
                "native_schedule",
                "trace_archive",
            ],
            Object,
        )
    }
}

fn catalog_presence<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<TrustedExtensionCatalogPin>>, D::Error> {
    Option::deserialize(d).map(Some)
}

fn catalog_set<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Vec<TrustedExtensionCatalogPin>>, D::Error> {
    let pins = Vec::<ExactPin>::deserialize(deserializer)?;
    if pins.is_empty() || pins.len() > 16 {
        return Err(serde::de::Error::custom(
            "catalog set must contain 1..=16 pins",
        ));
    }
    Ok(Some(pins.into_iter().map(|p| p.0).collect()))
}

/// Optional local adapter listener for one installed coglet. Sharing the service
/// `Arc` does not schedule Wasm by itself.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterConfig {
    pub socket: PathBuf,
    pub binding: PathBuf,
    pub uid: u32,
    pub coglet: String,
    /// Explicit owner-bound trusted-local policy, only honored by
    /// `DeviceHandler::new_with_adapters` with a nonempty adapter list.
    #[serde(default)]
    pub grants: Option<Value>,
}
