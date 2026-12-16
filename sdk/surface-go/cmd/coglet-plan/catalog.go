package main

import (
	"errors"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

// Config is caller-owned local evidence, not a grant or a wire contract. Reuse
// the bounded, duplicate-aware parser so opaque schema strings are never parsed
// as JSON or normalized. SDK constructors own all catalog/time validation.
func catalogInput(path string, prompt surface.PlanningPrompt) (map[string]string, error) {
	obj, err := readObject(path, []string{"revision", "expected_revision", "tools", "logical_time", "previous_logical_time", "window", "history", "request_full", "max_input_bytes"})
	if err != nil {
		return nil, err
	}
	d := catalogDecoder{}
	revision := d.text(obj["revision"])
	opts := surface.ProjectedPlanningOptions{
		ExpectedRevision:    d.text(obj["expected_revision"]),
		LogicalTime:         d.integer(obj["logical_time"]),
		PreviousLogicalTime: d.integer(obj["previous_logical_time"]),
		Policy:              surface.ToolDeferralPolicy{Window: d.window(obj["window"])},
	}
	limit := d.integer(obj["max_input_bytes"])
	// Check before int conversion, including on 32-bit hosts.
	if limit < 1 || limit > surface.MaxProjectedPlanningInputBytes {
		d.invalid = true
	}
	opts.MaxInputBytes = int(limit)
	toolsRaw := d.array(obj["tools"], surface.MaxToolDeferralTools)
	tools := make([]surface.ToolDeferralTool, len(toolsRaw))
	for i, raw := range toolsRaw {
		tool := d.object(raw, "id", "schema")
		tools[i] = surface.ToolDeferralTool{ID: d.text(tool["id"]), Schema: []byte(d.text(tool["schema"]))}
	}
	requested := d.array(obj["request_full"], surface.MaxToolDeferralTools)
	opts.RequestFull = make([]string, len(requested))
	for i, raw := range requested {
		opts.RequestFull[i] = d.text(raw)
	}
	if obj["history"] != nil {
		h := d.object(obj["history"], "coverage", "complete", "invocations")
		complete, ok := h["complete"].(bool)
		if !ok {
			d.invalid = true
		}
		history := &surface.ToolDeferralHistory{Coverage: d.window(h["coverage"]), Complete: complete}
		invocations := d.array(h["invocations"], surface.MaxToolDeferralInvocations)
		history.Invocations = make([]surface.ToolDeferralInvocation, len(invocations))
		for i, raw := range invocations {
			event := d.object(raw, "id", "tool_id", "time")
			history.Invocations[i] = surface.ToolDeferralInvocation{ID: d.text(event["id"]), ToolID: d.text(event["tool_id"]), Time: d.integer(event["time"])}
		}
		opts.History = history
	}
	if d.invalid {
		return nil, errors.New("catalog field types or bounds")
	}
	catalog, err := surface.NewProjectedPlanningCatalog(revision, tools)
	if err != nil {
		return nil, err
	}
	request, err := catalog.Assemble(prompt, opts)
	if err != nil {
		return nil, err
	}
	return request.GatewayInput(), nil
}

// Accumulate shape/type errors without including private values in diagnostics.
// Empty fallbacks let decoding finish safely, but never reach Assemble on error.
type catalogDecoder struct{ invalid bool }

func (d *catalogDecoder) object(raw any, fields ...string) map[string]any {
	obj, ok := raw.(map[string]any)
	if !ok || len(obj) != len(fields) {
		d.invalid = true
	}
	for _, field := range fields {
		if _, ok := obj[field]; !ok {
			d.invalid = true
		}
	}
	return obj
}
func (d *catalogDecoder) text(raw any) string {
	s, ok := raw.(string)
	if !ok {
		d.invalid = true
	}
	return s
}
func (d *catalogDecoder) integer(raw any) int64 {
	n, ok := raw.(int64)
	if !ok {
		d.invalid = true
	}
	return n
}
func (d *catalogDecoder) array(raw any, max int) []any {
	values, ok := raw.([]any)
	if !ok || len(values) > max {
		d.invalid = true
		return nil
	}
	return values
}
func (d *catalogDecoder) window(raw any) surface.ToolDeferralWindow {
	obj := d.object(raw, "start", "end")
	return surface.ToolDeferralWindow{Start: d.integer(obj["start"]), End: d.integer(obj["end"])}
}
