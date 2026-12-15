package surface_test

import (
	"fmt"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func ExampleAccountToolOverhead() {
	// Supply complete observations using one caller-selected counting basis.
	observation := surface.ToolOverheadObservation{
		ScopeID: "session:1", TokenCountBasis: "my-counter:v1",
		Requests: []surface.ToolOverheadRequest{
			{RequestID: "r1", Time: 10, CatalogComplete: true, InvocationsComplete: true,
				Tools: []surface.ToolOverheadCatalogEntry{{ToolID: "search:v1", SchemaTokens: 12}}},
			{RequestID: "r2", Time: 11, CatalogComplete: true, InvocationsComplete: true,
				Tools: []surface.ToolOverheadCatalogEntry{{ToolID: "search:v1", SchemaTokens: 12}},
				Invocations: []surface.ToolOverheadInvocation{
					{InvocationID: "i1", ToolID: "search:v1"}, {InvocationID: "i2", ToolID: "search:v1"}}},
		},
	}
	report, err := surface.AccountToolOverhead(observation, surface.ToolOverheadWindow{StartInclusive: 10, EndExclusive: 12})
	if err != nil {
		panic(err)
	}
	row := report.Tools[0]
	fmt.Println(row.ToolID, row.Exposures, row.Invocations, row.UnusedSuppliedSchemaTokens)
	fmt.Println(report.AccountingBasis, report.MeasuredProviderSavings == nil)
	// Output:
	// search:v1 2 2 12
	// caller_supplied_schema_token_counts true
}
