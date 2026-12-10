"""Output ownership shared by the Go and Rust file layouts."""
import re

from swift import _namespace_for_rule


def domain_rules(rules):
    """Group the full graph using Swift's qualified/unqualified ownership rule.

    Only filenames change: callers must still resolve names against all rules.
    Reject collisions rather than silently overwriting another domain's output.
    """
    groups = {}
    owners = {}
    for key in sorted(rules):
        namespace = _namespace_for_rule(key, rules)
        stem = ('unqualified' if namespace == '_unqualified'
                else re.sub(r'[^A-Za-z0-9_]', '_', namespace))
        if stem.casefold() in owners and owners[stem.casefold()] != namespace:
            raise ValueError(f'domain filename collision: {namespace!r} and {owners[stem.casefold()]!r}')
        owners[stem.casefold()] = namespace
        groups.setdefault(stem, []).append(key)
    return dict(sorted(groups.items()))
