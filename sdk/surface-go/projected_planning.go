package surface

import "errors"

// MaxProjectedPlanningInputBytes bounds the combined UTF-8 system/user bytes,
// not transport framing, tokens, provider cost or cache savings.
const MaxProjectedPlanningInputBytes = 16_777_216

var (
	ErrProjectedPlanningRevision = errors.New("projected planning: revision mismatch")
	ErrProjectedPlanningTime     = errors.New("projected planning: invalid logical time")
	ErrProjectedPlanningLimit    = errors.New("projected planning: input byte limit")
)

// ProjectedPlanningCatalog pins a caller revision and a defensive catalog
// snapshot. Revisions are caller-owned exact identities, not hashes or grants.
// Construct a new snapshot when the granted catalog changes; do not reuse its
// revision for different bytes. No model-provided schema is accepted here.
type ProjectedPlanningCatalog struct {
	revision string
	catalog  *ToolDeferralCatalog
}

// NewProjectedPlanningCatalog pins opaque UTF-8 schemas using the existing
// ToolDeferralCatalog validation and copy semantics. Revision uses its ID grammar.
func NewProjectedPlanningCatalog(revision string, tools []ToolDeferralTool) (*ProjectedPlanningCatalog, error) {
	if err := toolDeferralIdentity(revision); err != nil {
		return nil, err
	}
	catalog, err := NewToolDeferralCatalog(tools)
	if err != nil {
		return nil, err
	}
	return &ProjectedPlanningCatalog{revision: revision, catalog: catalog}, nil
}

// ProjectedPlanningOptions is entirely local. Logical times share the history's
// caller-defined domain; no ambient clock is read. Policy and history coverage
// must end at or before LogicalTime. MaxInputBytes is inclusive and required,
// in 1..MaxProjectedPlanningInputBytes. RequestFull contains IDs only.
type ProjectedPlanningOptions struct {
	ExpectedRevision    string
	LogicalTime         int64
	PreviousLogicalTime int64
	Policy              ToolDeferralPolicy
	History             *ToolDeferralHistory
	RequestFull         []string
	MaxInputBytes       int
}

// ProjectedPlanningRequest separates gateway strings from local evidence.
// Only GatewayInput belongs in the existing gateway request_body. Projection
// accounting describes its base64 JSON catalog, not the assembled user tail.
// InputBytes is exactly len(System)+len(User), excluding transport JSON framing.
type ProjectedPlanningRequest struct {
	System      string
	User        string
	Revision    string
	LogicalTime int64
	Projection  ToolDeferralProjection
	Expansion   []ToolDeferralTool
	InputBytes  int
}

// GatewayInput returns a fresh map with exactly the gateway's two string keys.
func (r ProjectedPlanningRequest) GatewayInput() map[string]string {
	return map[string]string{"system": r.System, "user": r.User}
}

// Assemble projects and expands against the original pinned catalog, then uses
// PlanningPrompt.Build without modifying the caller's prompt. System fields are
// unchanged. User observations become {observations: <original>, tool_catalog:
// <array of {id, optional schema}>}; schemas are JSON strings whose decoded UTF-8
// bytes are the original opaque bytes, not parsed or rewritten schemas.
//
// Missing/incomplete history retains full schemas. Any validation or output
// limit failure returns the zero request, never a publishable prefix. No inputs
// or results are retained or mutated. Callers must bound prompt inputs and not
// mutate them concurrently, as for PlanningPrompt itself. This opt-in helper
// sends nothing, validates no model reply, and changes no grants or defaults.
func (c *ProjectedPlanningCatalog) Assemble(prompt PlanningPrompt, opts ProjectedPlanningOptions) (ProjectedPlanningRequest, error) {
	if c == nil || c.catalog == nil || opts.ExpectedRevision != c.revision {
		return ProjectedPlanningRequest{}, ErrProjectedPlanningRevision
	}
	if opts.PreviousLogicalTime < 0 || opts.LogicalTime < opts.PreviousLogicalTime || opts.LogicalTime > MaxToolDeferralTime ||
		opts.Policy.Window.End > opts.LogicalTime || (opts.History != nil && opts.History.Coverage.End > opts.LogicalTime) {
		return ProjectedPlanningRequest{}, ErrProjectedPlanningTime
	}
	if opts.MaxInputBytes < 1 || opts.MaxInputBytes > MaxProjectedPlanningInputBytes {
		return ProjectedPlanningRequest{}, ErrProjectedPlanningLimit
	}
	projection, err := c.catalog.Project(opts.Policy, opts.History, opts.RequestFull)
	if err != nil {
		return ProjectedPlanningRequest{}, err
	}
	expansion, err := c.catalog.RestoreGranted(opts.RequestFull)
	if err != nil {
		return ProjectedPlanningRequest{}, err
	}
	entries := make([]PlanningJSON, len(projection.Entries))
	for i, entry := range projection.Entries {
		fields := map[string]PlanningJSON{"id": PlanningString(entry.ID)}
		if entry.Presentation == ToolDeferralFull {
			fields["schema"] = PlanningString(string(entry.Schema))
		}
		entries[i] = PlanningObject(fields)
	}
	prompt.Observations = PlanningObject(map[string]PlanningJSON{
		"observations": prompt.Observations,
		"tool_catalog": PlanningArray(entries...),
	})
	system, user := prompt.Build()
	// Subtraction avoids overflow even for caller-sized standing/tail inputs.
	if len(system) > opts.MaxInputBytes || len(user) > opts.MaxInputBytes-len(system) {
		return ProjectedPlanningRequest{}, ErrProjectedPlanningLimit
	}
	return ProjectedPlanningRequest{
		System: system, User: user, Revision: c.revision, LogicalTime: opts.LogicalTime,
		Projection: projection, Expansion: expansion, InputBytes: len(system) + len(user),
	}, nil
}
