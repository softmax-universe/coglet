"""Compact local router2 fixture strings; not a protocol encoding."""
import re


def compact(text):
    """Replace only synthetic X padding, preserving every surrounding hex digit."""
    parts = []
    offset = 0
    for match in re.finditer(r'(?:3538){100,}|(?:58){100,}', text):
        parts.append(text[offset:match.start()])
        unit = '3538' if match.group().startswith('3538') else '58'
        parts.append({'repeat': unit, 'count': len(match.group()) // len(unit)})
        offset = match.end()
    if not parts:
        return text
    parts.append(text[offset:])
    return parts


def expand(value):
    if isinstance(value, str):
        return value
    return ''.join(part if isinstance(part, str) else part['repeat'] * part['count']
                   for part in value)
