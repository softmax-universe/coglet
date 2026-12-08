Owner: Aurora t_cd82301af414497d. Stacked on draft #551, exact 09e8c133; this slice is 1,001 changed lines against that prerequisite and must not land the prerequisite as part of this PR.

Required invariant: same original authenticated Rust TLS provider and exact runtime speech session back the Swift control owner. Contiguous recipient source consumption precedes one-shot native WAL admission; only completed final-writer custody yields a consumable terminal; native fence finishes before SDK teardown. No caller provider ID, arguments or result enters the control API.

Suggested mechanism: opt-in in-process opaque Rust capability/function table plus Swift adapter, not a helper-process pointer/RPC. Real signed/TLS test loads Swift into the Rust process. Existing Store + DeviceHandler final-writer gates remain unchanged; Foundation send cannot substitute.

Working scope: original control peer only. In-process embedding is explicit. Startup supervision/helper-process wiring, durable process-loss lifecycle and full L4 qualification remain separate. RuntimeHost's default browser refusal is unchanged. No enrollment, key, opt-in, publisher, public wire or consent changes.

Verification in progress: Rust feature cargo check and structure check passed; all 113 Swift surface XCTest cases passed using relative TMPDIR in the assigned scratch directory (initial long TMPDIR exposed the existing Unix-socket pathname limit). Actual signed/TLS cross-language recipe, focused refusal tests, exact-head independent cold review and required CI remain pending. Draft until those pass.
