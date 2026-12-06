"""Read-only Linux syscall proof for the actual negative operator build.

No producer hook, altered executable, intercepted reply or synthetic CI input.
Capture only paths/process exit, never read/write buffers or environment values.
The isolated child performs one request; ready/request-read file opens delimit it.
"""
import re


CASES = ("protected-source-substitution", "protected-output-pin-substitution",
         "protected-rewrite-failure", "protected-gate-failure")


def verify_trace(text, root, case):
    if case not in CASES:
        raise ValueError("unknown refusal probe case")
    lines = text.splitlines()
    begin = [i for i, line in enumerate(lines)
             if f'"{root}/operator-ready.pending"' in line and "O_WRONLY" in line
             and re.search(r"= [0-9]+", line)]
    end = [i for i, line in enumerate(lines)
           if f'"{root}/operator-request.json"' in line and "O_RDONLY" in line
           and re.search(r"= [0-9]+", line)]
    if len(begin) != 1 or len(end) != 1 or begin[0] >= end[0]:
        raise ValueError("missing/ambiguous actual operator request interval")
    interval = lines[begin[0] + 1:end[0]]
    attempts = 2 if case in ("protected-rewrite-failure", "protected-gate-failure") else 1
    opened = []
    source_indices = []
    for name in ("guest.wat", "manifest.json"):
        matches = [i for i, line in enumerate(interval)
                   if f'<{root}/source>, "{name}", O_RDONLY' in line
                   and "O_NOFOLLOW" in line and re.search(r"= [0-9]+", line)]
        if len(matches) != attempts:
            raise ValueError(f"actual operator never uniquely read pinned source: {name}")
        source_indices.append(matches)
        opened.extend(interval[i] for i in matches)
    # Builder::compile reads source only AFTER its own R3Config::load succeeds.
    # Thus the disposable prerequisite load cannot mask the operator's failure.
    tools = []
    for index, line in enumerate(interval):
        match = re.match(r'^(\d+) +execve\("[^"\n]+/(coglet-transform(?:-gate)?)", (\[[^\n]*\]), [^\n]*\) += 0$', line)
        if not match:
            continue
        pid, name, argv = match.groups()
        exits = [(i, x, re.match(rf'^{pid} +exit_group\(([0-9]+)\)', x))
                 for i, x in enumerate(interval) if i > index]
        exits = [(i, x, m) for i, x, m in exits if m]
        if len(exits) != 1:
            raise ValueError("actual authenticated tool missing unique exit")
        exited, exit_line, status = exits[0]
        if tools and index <= tools[-1]["exit_index"]:
            raise ValueError("overlapping/out-of-order authenticated tools")
        tools.append({"pid": pid, "name": name, "source_query": '"--source"' in argv,
                      "exec": line, "exit": exit_line, "status": int(status[1]),
                      "exec_index": index, "exit_index": exited})
    expected = {
        "protected-source-substitution": [],
        "protected-output-pin-substitution": [("coglet-transform", True, 0), ("coglet-transform", False, 0)],
        "protected-rewrite-failure": [("coglet-transform", True, 0), ("coglet-transform", False, 1)],
        "protected-gate-failure": [("coglet-transform", True, 0), ("coglet-transform", False, 0),
                                   ("coglet-transform-gate", False, 1)],
    }[case]
    group_size = len(expected)
    expected = expected * attempts
    actual = [(x["name"], x["source_query"], x["status"]) for x in tools]
    if actual != expected:
        raise ValueError(f"actual operator authenticated phases mismatch: {actual!r} != {expected!r}")
    # Every tool must occur after both actual source reads; a setup transform
    # or a later observer cannot qualify this request's progress.
    if tools:
        for attempt in range(attempts):
            first = tools[attempt * group_size]["exec_index"]
            previous = tools[attempt * group_size - 1]["exit_index"] if attempt else -1
            if any(not previous < indices[attempt] < first for indices in source_indices):
                raise ValueError("authenticated tool precedes actual source reads or overlaps attempts")
    return {"case": case, "source_opens": opened, "bounded_build_attempts": attempts,
            "transforms": [x for x in tools if x["name"] == "coglet-transform"],
            "gates": [x for x in tools if x["name"] == "coglet-transform-gate"],
            "actual_operator_protected_load_reached_compile": True}
