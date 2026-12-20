"""Run: uv run --project sdk/surface-python --locked python sdk/surface-python/examples/tool_overhead.py"""
from coglet_surface.tool_overhead import (
    CatalogEntry, Invocation, Observation, Request, Window, account_tool_overhead,
)


def main():
    tools = (CatalogEntry("search.v1", 20), CatalogEntry("weather.v1", 30))
    observation = Observation("example-session", "caller-tokenizer-v1", (
        Request("r1", 0, True, True, tools, (Invocation("i1", "search.v1"),)),
        Request("r2", 1, True, True, tools, (Invocation("i2", "weather.v1"),)),
    ))
    report = account_tool_overhead(observation, Window(0, 2))
    for row in report.tools:
        print(f"{row.tool_id}: {row.counts.unused_supplied_schema_tokens} unused supplied tokens")
    print(f"Unused supplied schema tokens: {report.totals.unused_supplied_schema_tokens}")
    print(f"Measured provider savings: {report.measured_provider_savings} (unknown)")


if __name__ == "__main__":
    main()
