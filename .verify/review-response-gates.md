Addressed the independent exact-head c50d6d9f review and observed rust-core/rust-runtime CI failure in 14329460872978316cc2e249ad37fbd9126f6ab4:

- DeviceHandler::embedded_browser_peer_fixture is now cfg(all(test, unix, feature = "native-engine", feature = "browser-provider-native")), matching its only caller.
- test_health and publication test_ciphertext_written are now cfg(all(test, feature = "native-engine")) inside their existing unix/browser-provider-native modules.
- No dead_code allow/expect, lint suppression, production change or check waiver.

Local strict targeted checks passed for BOTH feature configurations:
  cargo clippy --locked --no-deps -p coglet-runtime --lib --tests -- -D warnings
  cargo clippy --locked --no-deps -p coglet-runtime --lib --tests --features browser-provider-native -- -D warnings

The no-deps boundary is explicit: the unsuppressed dependency-wide macOS invocation still reports unchanged coglet-hub/src/build/r3.rs:26 needless_return. Required Linux CI is being rerun normally; neither that failure nor any required check is waived. Prior actual signed original-control suite passed all10 at c50d6d9f; current gated-head rerun is in progress.

Parent551 is now merged and this PR targets main. Current slice remains within1,500LOC. Please confirm the bounded cfg-only repair on the new exact head; runtime/Swift logic is unchanged from the independently reviewed code. PR remains draft pending exact-head confirmation and required CI/queue.
