package surface

// NoulScreenDecision is a local screening recommendation, not a truth verdict,
// authorization, grant, or instruction to execute. Only NoulScreenProceed
// recommends considering the downstream call; all other outcomes leave fallback
// entirely to the caller. The zero value does not recommend proceeding.
type NoulScreenDecision string

const (
	NoulScreenProceed          NoulScreenDecision = "proceed"
	NoulScreenNegative         NoulScreenDecision = "negative"
	NoulScreenUncertain        NoulScreenDecision = "uncertain"
	NoulScreenBackendError     NoulScreenDecision = "backend_error"
	NoulScreenMalformed        NoulScreenDecision = "malformed"
	NoulScreenInvalidThreshold NoulScreenDecision = "invalid_threshold"
)

// ScreenNoul compares a caller-supplied, recorded P(true) with a caller-owned
// threshold, both in integer millionths [0, 1_000_000]. This is a local helper,
// not a wire decoder. Backend probabilities are uncalibrated reports, not
// evidence of measured reliability or independent application authority.
//
// Unlike RouteNoul's certainty routing, this screen compares raw P(true), NOT
// max(P(true), P(false)). Equality proceeds, even at thresholds 0 and 1_000_000.
// Below threshold, P(true) < 500_000 is negative (not a claim of confident false);
// otherwise it is uncertain. A caller choosing a threshold <= 500_000 explicitly
// permits proceeding on a non-majority answer. Neither outcome silently invokes
// fallback. Validation precedence is invalid threshold, backend error, malformed
// answer, then the raw comparison. Nil answers are malformed.
//
// The application must independently check legality, current grants, safety and
// authority before any downstream call or effect, and explicitly choose what to
// do on every non-proceed result. This function never calls a provider, expensive
// callback, action or fallback, performs no I/O, and retains no input references.
// Inputs must not be concurrently mutated during the call. Replaying the same
// inputs produces the same decision without consulting time or randomness.
func ScreenNoul(answer *Millionths, backendErr error, threshold Millionths) NoulScreenDecision {
	if !threshold.valid() {
		return NoulScreenInvalidThreshold
	}
	if backendErr != nil {
		return NoulScreenBackendError
	}
	if answer == nil || !answer.valid() {
		return NoulScreenMalformed
	}
	if *answer >= threshold {
		return NoulScreenProceed
	}
	if *answer < probabilityScale/2 {
		return NoulScreenNegative
	}
	return NoulScreenUncertain
}
