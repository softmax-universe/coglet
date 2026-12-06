# Original-WAL admission and recovery

## Supported construction seam

Products continue to configure `DeviceHandler` with the original `TargetPin`
(`contract_profile`, exact `trusted_extension_catalog` bytes/SHA-256 or the
ordered `trusted_extension_catalogs` set and, when
selected, `gateway_origin` plus `native_schedule`). Initial installation uses
existing managed `hub.install` admission. It is not a two-stage unmanaged
`RuntimeService::open` followed by metadata adoption. The complete original
setup and installation binding are in the first committed managed frame,
including when a legacy hash migration follows.

Existing `DeviceHandler::drain_receiver(&self, coglet: &str) -> Result<()>`
recovers the target through that handler. After successful recovery,
`DeviceHandler::share_service(&self, coglet: &str)` returns the same
`Arc<Mutex<RuntimeService>>` owned by the receiver. Existing `SurfaceListener`
attachment can use that Arc. Consumers must not independently preflight, repair,
or reopen the WAL, and must not construct a second service for that path.
These are existing APIs; the pending-store handoff remains crate-private and
is not a new product/RPC/C-ABI contract.

The persistent parent namespace must be private to the supervisor. The lock is
on the original WAL inode/open file description, not a sidecar or another DB.
Same-UID hostile namespace replacement is outside this existing boundary.

## Admission order

### Managed trusted-local catalog sets

Each target may configure `trusted_extension_catalogs` as a nonempty list of at
most 16 closed `{ "json": "<exact UTF-8 JSON>", "sha256": "<lowercase digest>" }`
records. Singular and plural field presence is mutually exclusive (even null);
plural null, malformed records, unknown fields and empty/oversized sets refuse.
The legacy singular form and absent-artifact behavior are unchanged.
This includes the separately landed legacy singular `additional` flat set
(up to seven children). Plural records remain exact two-field pins: they do not
accept `additional`, even empty, and Rust callers cannot nest that legacy form
inside the plural set.

Every artifact is verified under the target's one explicit `contract_profile`,
then combined by `TrustedExtensionCatalog::compose`. Its existing entry,
operation, resource and schema-URI collision checks remain unchanged; disjoint
units may share a namespace and schema-rule names stay artifact-local. No
merged artifact is manufactured. Capability advertisements, guest code and
network requests cannot supply pins or grant authority.

Install retains the ordered digest list and profile in the original managed
identity, in addition to the canonical composed runtime catalog pin. Recovery
checks that identity before WAL repair or service publication. Reordering,
removing, replacing or adding a unit, removing the set, or changing profile
refuses; the canonical composite hash alone deliberately does not bind order.
All units share the same managed service, native scheduler and WAL. This is
local provisioning, not an SDK wire change or additional permission.

| Requirement | Named test |
| --- | --- |
| Closed records, 1/16 boundaries, bad digests, conflicting selectors, shared profile | `managed_catalog_set_closed_shape_bounds_and_exact_pins` |
| Duplicate units and each existing compose collision; disjoint same namespace allowed | `managed_catalog_set_preserves_all_compose_collision_rules` |
| Installed catalog resolves two namespaces and their distinct schemas after WAL reopen | `managed_catalog_set_installed_service_resolves_both_namespaces_after_reopen` |
| Duplicate raw JSON fields, sequence records and mixed compose profiles refuse | `managed_catalog_set_raw_json_rejects_duplicate_keys_and_sequence_records` |
| Original positional target layout, optional tails and singular/absent artifact remain supported, without a plural positional slot | `managed_catalog_set_preserves_legacy_positional_targets` |
| Length-driven struct deserializers retain the original eight-field inventory | `managed_catalog_set_legacy_length_driven_struct_decoder` |
| Legacy unsigned map field identifiers retain their ordinals, duplicate and selector conflict checks | `managed_catalog_set_preserves_legacy_ordinal_map_fields` |
| Encrypted loopback signed patch/install, successor, unchanged ordered-set reopen, six changed-source refusals preserving a torn original WAL before normal recovery, native step and journal reopen | `managed_catalog_set_production_install_recovery_and_native_step` |
| Legacy singular managed install/recovery/native start | `managed_catalog_production_patch_install_recovery_and_native_start` |
| Actual Linux `cogletd --router-service` signed install, native journal, SIGKILL/restart, original receipts and torn-WAL source refusals | `managed_catalog_set_daemon_signed_install_sigkill_recovery_and_source_refusal` |
| No artifact does not authorize extensions | `managed_catalog_no_config_does_not_authorize_extension_actions` |

The native step is synthetic Linux execution, not product guest/HA/provider or
device qualification. Default-build runs assert native-start refusal separately.

### Original store ownership

1. Open/create-new the original WAL and acquire its exclusive flock. An
   existing file is opened without creation or symlink following. A missing
   file may bootstrap only on the initial writable constructor path.
2. Decode and verify every complete frame and the checksum chain without
   changing bytes. Retain the first committed state and the last complete
   offset. Existing empty or torn-first-frame files refuse on this protected
   path, even if a previous bootstrap failed before its first commit.
3. Validate the first state's exact origin/catalog/profile pins and original
   setup against configuration, and validate the recovered service, retained
   records and policies. DeviceHandler verifies the retained install identity's
   original router/target signature before repair or cache publication, not
   only in a later running-recovery check. A pinned managed service must have its installation
   binding in that original frame; a later frame cannot supply missing pins or
   replace the original identity/receipt/scope. Historical unpinned managed
   lifecycles retain their compatibility path; they do not authorize adoption
   into a newly pinned origin/catalog.
4. Only after admission may an ordinary incomplete trailing header/body be
   truncated to the verified established prefix. Corruption, unknown frame
   fields, checksum errors and invalid lengths are not torn-tail recovery.
5. Move that same locked store into the sole service and retain it in the
   handler's service map. There is no unlock/reopen between inspection,
   validation, repair and receiver ownership. Appends are denied while
   admission is pending.

Refused existing bytes remain byte-for-byte unchanged. This is not a guarantee
of rollback after an admitted repair encounters an I/O failure, nor permission
to clear an unknown guest-attempt fence. It does not change grant, private
ownership, guest-read, managed lifecycle or executable replay policy.

`RuntimeService::open` without origin, catalog or managed-install policy retains
its ordinary unmanaged empty-file reservation compatibility (used by the
memory runner's application-owned `create_new` reservation). That path is not
admission for expected origin/catalog pins or an initial DeviceHandler install;
nonempty torn first frames still refuse. It is not the supported receiver
construction seam.

`DurableStore::open_completed` and `RuntimeService::open_completed` remain
existing-only/read-only inspection paths. They refuse incomplete WALs and
provide no writable ownership handoff. The raw low-level
`DurableStore::open` remains a generic repairing store API without expected
service pins; it is not a product admission/preflight API.

## Requirement-to-test matrix

All cases use synthetic files and identities. Names below are Rust test names,
not frozen wire corpus names.

| Requirement | Named test |
| --- | --- |
| Matching established partial header/body recovers; completed inspection refuses the same torn bytes | `wal_admission_matching_established_header_and_body_tails_recover` |
| Wrong/missing origin/catalog, unbound prefix and changed setup preserve bytes repeatedly | `wal_admission_unbound_foreign_and_mismatched_pins_never_repair` |
| Empty, torn first header/body, zero length, corruption and unknown frame fields refuse unchanged | `wal_admission_empty_torn_first_corrupt_and_unknown_frame_unchanged` |
| Later valid pins cannot adopt an unpinned original frame | `wal_admission_unpinned_first_frame_cannot_be_rebound_by_later_frame` |
| Separate executed subprocess cannot acquire the original flock before/during/after handoff; can acquire after retirement | `wal_admission_pending_original_flock_survives_owned_service_handoff` |
| Cold install retry rejects changed identity/actor/ticket before repair/cache, then original retry recovers | `wal_admission_cold_install_retry_checks_identity_and_scope_before_repair` |
| Handler repairs established tails into its one shared service Arc | `wal_admission_handler_established_tails_recover_into_sole_shared_service` |
| Handler refuses unbound/invalid files without repair or service cache entry | `wal_admission_handler_refusal_does_not_repair_or_cache_unbound_bytes` |
| Matching setup/catalog with a foreign signed install router or target refuses before repair/cache | `wal_admission_foreign_install_binding_refuses_before_repair_and_cache` |
| First current/legacy managed frame includes original binding | `wal_admission_install_first_frame_has_complete_original_binding` |
| Invalid/missing/replaced original managed identity, receipt or scope cannot be supplied later | `wal_admission_original_managed_binding_cannot_be_replaced_by_later_frame` |
| Ordinary unmanaged empty-file reservation remains compatible, without admitting expected pins or managed constructor bootstrap | `wal_admission_reserved_unpinned_compatibility_cannot_bootstrap_expected_pins` |
| Read-only completed inspection creates nothing and preserves an intact file | `wal_admission_completed_inspection_is_read_only_and_existing_only` |
| A historical migration-first frame retains the original root for intact/torn recovery | `wal_admission_migration_first_frame_retains_original_setup_recovery` |
| Native-configured handler recovers matching original origin/catalog header/body tails | `wal_admission_handler_matching_origin_and_catalog_recover_torn_tails` |
| Native-configured handler checks original origin before repairing | `wal_admission_handler_origin_mismatch_preserves_torn_tail` |

Run the default runtime package suite and the `native-engine` plus
`private-ownership-foundation` package suites, including the existing completed
inspection, guest-read and private recovery tests. Frozen negotiation corpus
checks remain distinct from operational tests. These tests do not establish
BB product provenance, a private receiver subsystem, provider effects,
installation/deployment qualification, physical devices or iOS execution.
