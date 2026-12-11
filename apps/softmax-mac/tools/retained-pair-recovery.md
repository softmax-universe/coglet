# Retained pair receipt recovery

Required invariant: preserve the retained hub/device/coglet identities, original
compiled archives and qualification/issuer pins, exact target/actor grants,
event/action policy, native interlocks and terminal operation history. Receipt
authorization is mandatory; neither a valid signature nor a configuration file
alone grants runtime authority.

This repair is deliberately limited to a delegation that omitted `hub.receipt`.
It accepts the same retained signer, hub, device and target, a strictly higher
signed delegation generation, the old method set plus **only** `hub.receipt`, and
no expiry extension. It is not generic policy/ownership transfer or revival of a
revoked delegation. Ordinary `register-coglet` remains immutable.

Suggested mechanism (all paths are explicit private owner files):

1. With the router stopped under its normal deployment/state lock, run
   `coglet-hub preview-coglet-registration STATE_DIR REGISTRATION.json` for each
   proposed registration. This signs with retained keys but never opens/writes the
   Kernel Store, enrolls a device or installs a grant. The pair preparation tool
   does this for **both** members and checks all initial-deploy methods, including
   receipt, against the signed methods, exact-target proposed peer grants and
   protected operator ceilings before registering either member. These are
   planned-configuration checks, not claims that live receiver grants exist.
   Live dispatch continues to intersect current enrollment, grants and delegation.
2. For an already registered target, explicitly provision only its missing
   exact-target `hub.receipt` router grant through the existing authenticated
   `grant.provision` operator path and its protected ceiling. Keep the existing
   grant generation/expiry. No invitation or wildcard target is a substitute.
3. Write a rotation plan with `expected` equal to the complete retained
   registration and `replacement` equal to the retained registration-input JSON
   with higher `delegation_generation` and the one added method. Run
   `coglet-hub rotate-coglet-delegation STATE_DIR ROTATION.json` as the state owner
   with the router stopped. Every replacement method must already have a live
   exact-target grant at the retained generation and covering the delegation
   expiry. Registry, Authority and audit commit in one IMMEDIATE transaction.
   Exact retries verify current active proof; stale/revoked proofs fail closed.
4. Update the protected recipe's signed delegation and receiver target's
   `delegation_generation` to the returned proof, preserving all other recipe,
   artifact, native schedule and receiver settings. For protected configuration
   merges, pass the complete retained record as explicit `expected=` to
   `merge_exact`, `merge_grants` or `merge_exact_recipe`; defaults still refuse
   replacement. These structural helpers do not verify signatures or install
   authority: use only the production rotation CLI's verified output. Recipe
   profile/source/issuer/archive pins and delegation ID cannot change. Grant
   replacements require a higher generation without an expiry extension.
   Do not rerun pair preparation,
   requalify/relabel archives, mint identities or restore/copy over a database.
5. On the receiver, use the state owner's public command
   `coglet recover-receiver-receipt --plan RECOVERY.json --authority EXISTING.db`.
   Its closed plan contains `hub`, `device`, `coglet`, `expected` (old signed
   delegation), `replacement` (new signed delegation), `actor`,
   `grant_generation`, and `expires`. It reads no private keys. The existing
   exact actor/non-ticket `hub.status` scope must be authorized; receipt cannot
   outlive that scope or the new delegation. It adds only receipt's exact grant
   and scope, and rotates the existing proof in one writer transaction. Other
   targets, grants, scopes, enrollment and operation records remain unchanged.
   Existing/revoked receipt scopes are not overwritten or revived. Stop/restart
   only the retained receiver to load its updated target pin; do not change the
   signed application or native safety configuration. SQLite serializes actual
   Authority writes; do not invent a global host/process-exclusion prerequisite.
6. Read back both hosts' exact active proof, scoped grants and process health.
   Preserve every old terminal failed deploy ID. A later authorized deployment
   uses a separately recorded fresh operation ID; never retry a terminal failed
   ID or interpret cached failure as a new wire attempt. Final pair installation
   and actual Face/browser host health remain the delivery owner's responsibility.

Tests: `cargo test --locked -p coglet-hub --test registration_rotation`,
`cargo test --locked -p coglet-cli --test receiver_recovery`, and
`python3 -m unittest discover -s apps/softmax-mac/tools -p test_provision_compiled_pair.py`.
These qualify trusted-local recovery/configuration boundaries, not native browser
execution, consent, live guest installation or the L4 gates.
