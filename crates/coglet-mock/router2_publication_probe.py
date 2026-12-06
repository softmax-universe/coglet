"""Read-only Linux syscall proof for the actual negative operator build.

No producer hook, altered executable, intercepted reply or synthetic CI input.
Capture only paths/process exit, never read/write buffers or environment values.
The isolated child performs one request; ready/request-read file opens delimit it.
"""
import re


def verify_trace(text, root, case):
    if case not in ("protected-source-substitution", "protected-output-pin-substitution"):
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
    opened = []
    for name in ("guest.wat", "manifest.json"):
        matches = [line for line in interval
                   if f'<{root}/source>, "{name}", O_RDONLY' in line
                   and "O_NOFOLLOW" in line and re.search(r"= [0-9]+", line)]
        if len(matches) != 1:
            raise ValueError(f"actual operator never uniquely read pinned source: {name}")
        opened.extend(matches)
    # Builder::compile reads source only AFTER its own R3Config::load succeeds.
    # Thus the disposable prerequisite load cannot mask the operator's failure.
    transforms = []
    for line in interval:
        match = re.match(r'^(\d+) +execve\("[^"\n]+/coglet-transform", (\[[^\n]*\]), [^\n]*\) += 0$', line)
        if match:
            pid, argv = match.groups()
            exited = [x for x in interval if re.match(rf'^{pid} +exit_group\(0\)', x)]
            if len(exited) != 1:
                raise ValueError("actual authenticated transform did not exit successfully")
            transforms.append({"pid": pid, "source_query": '"--source"' in argv,
                               "exec": line, "exit": exited[0]})
    if case == "protected-output-pin-substitution":
        if len(transforms) != 2 or sorted(x["source_query"] for x in transforms) != [False, True]:
            raise ValueError("actual operator did not complete source check and rewrite")
    elif transforms:
        raise ValueError("source substitution unexpectedly reached transform")
    return {"case": case, "source_opens": opened, "transforms": transforms,
            "actual_operator_protected_load_reached_compile": True}
