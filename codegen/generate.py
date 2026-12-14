#!/usr/bin/env python3
"""Fail-closed CDDL compiler. Shared IR is documented in codegen/IR.md."""
import argparse
import json
import keyword
from pathlib import Path
import re
import subprocess
import sys

from cddl import parse, parse_files
from contracts import schema_paths

ROOT = Path(__file__).resolve().parents[1]
RUST_KEYWORDS = set('as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while abstract become box do final macro override priv typeof unsized virtual yield try gen'.split())
RESERVED_TYPES = {'Message', 'Any', 'Literal', 'ClassVar', 'String', 'Option', 'Vec', 'SCHEMA', 'RECORDS', 'Result', 'Serialize', 'Deserialize'}


def title(name):
    result = ''.join(part[:1].upper() + part[1:] for part in re.split(r'[-_:]+', name.replace('$', '')))
    if not result or not result.isascii() or not result.isidentifier() or result in RESERVED_TYPES or result in RUST_KEYWORDS:
        raise ValueError(f'unsupported/reserved generated type identifier {name!r} -> {result!r}')
    return result


def identifier(key):
    ident = key.replace('-', '_')
    if not ident.isascii() or not ident.isidentifier() or ident.startswith('_'):
        raise ValueError(f'unsupported field identifier {key!r}')
    if keyword.iskeyword(ident) or keyword.issoftkeyword(ident) or ident in RUST_KEYWORDS:
        ident += '_'
    if ident in ('to_cbor', 'from_cbor'):
        raise ValueError(f'reserved Message field {key!r}')
    return ident


def rust_type(node):
    op = node['op']
    if op == 'ref': return title(node['name'])
    if op in ('intersection', 'default'):
        return rust_type(node['items'][0] if op == 'intersection' else node['item'])
    if op in ('regexp', 'size') or op == 'primitive' and node['name'] == 'tstr': return 'String'
    if op == 'primitive' and node['name'] == 'bool': return 'bool'
    if op == 'range' and node['min'] >= 0: return 'u64'
    if op == 'array': return f'Vec<{rust_type(node["item"])}>'
    if op in ('map', 'record'): return 'std::collections::BTreeMap<String, ciborium::Value>'
    if op == 'literal' and type(node['value']) is bool: return 'bool'
    if op == 'literal' and isinstance(node['value'], str): return 'String'
    if op == 'union' and all(n['op'] == 'ref' and n['name'].endswith('-id') for n in node['items']): return 'String'
    if op == 'union' and all(n['op'] == 'literal' and isinstance(n['value'], str) for n in node['items']): return 'String'
    return 'ciborium::Value'


def python_type(node):
    op = node['op']
    if op == 'ref': return title(node['name'])
    if op in ('intersection', 'default'):
        return python_type(node['items'][0] if op == 'intersection' else node['item'])
    if op in ('regexp', 'size') or op == 'primitive' and node['name'] == 'tstr': return 'str'
    if op == 'primitive' and node['name'] == 'bool': return 'bool'
    if op == 'range': return 'int'
    if op == 'literal': return 'Literal[' + repr(node['value']) + ']'
    if op == 'array': return f'list[{python_type(node["item"])}]'
    if op in ('map', 'record'): return 'dict[str, Any]'
    if op == 'tuple': return 'list[Any]'
    return 'Any'


SWIFT_GENERATED_DIR = 'sdk/surface-swift/Sources/CogletTypes/Generated'
RUST_GENERATED_DIR = 'crates/coglet-types/src/generated'


def target_rules(rules, target, contracts):
    """Select domain roots from the complete graph, retaining reference closure.

    Filtering after parse_files preserves ambiguous aliases and import resolution.
    """
    from domains import domain_rules
    from contracts import selected
    keep = set()
    for domain, keys in domain_rules(rules).items():
        if domain not in contracts or selected(contracts[domain], target):
            keep.update(keys)

    def references(node):
        if isinstance(node, dict):
            if node.get('op') == 'ref':
                yield node['name']
            for value in node.values():
                yield from references(value)
        elif isinstance(node, list):
            for value in node:
                yield from references(value)
    pending = list(keep)
    while pending:
        for ref in references(rules[pending.pop()]):
            if ref not in keep:
                keep.add(ref)
                pending.append(ref)
    return {key: node for key, node in rules.items() if key in keep}


def generate(rules, contracts=None):
    if contracts is None:
        return _generate(rules)
    outputs = {}
    cache = {}
    for target, prefix in [('rust', 'crates/'), ('python', 'sdk/surface-python/'),
                           ('go', 'sdk/surface-go/'), ('swift', 'sdk/surface-swift/')]:
        selected_rules = target_rules(rules, target, contracts)
        key = tuple(selected_rules)
        if key not in cache:
            cache[key] = _generate(selected_rules)
        outputs.update({path: text for path, text in cache[key].items() if path.startswith(prefix)})
    return outputs


def _generate(rules):
    from swift import generate_swift_files
    swift_files = generate_swift_files(rules)
    # Reserve every generated type, including synthetic union variants, up front.
    used = {}
    def reserve(ident, source):
        if ident in used:
            raise ValueError(f'generated identifier collision: {source!r} and {used[ident]!r} -> {ident}')
        used[ident] = source
    for name, node in rules.items():
        reserve(title(name), name)
        variants = node['items'] if node['op'] == 'union' else [node]
        if len(variants) > 1 and all(v['op'] == 'record' and 'rest' not in v for v in variants):
            for i in range(len(variants)): reserve(title(name) + str(i+1), name + f' variant {i+1}')
    ir = json.dumps(rules, sort_keys=True, separators=(',', ':'))
    # A quoted Rust string cannot be terminated by schema-controlled raw delimiters.
    rust = ['// Generated by codegen/run. DO NOT EDIT.',
            'pub const SCHEMA_JSON: &str = ' + json.dumps(ir, ensure_ascii=False) + ';']
    # Each fresh reactor parses only rules it actually evaluates. Keep the full
    # IR for explicit-schema consumers and verify the two representations agree.
    rust.append('pub(crate) const SCHEMA_RULES: &[(&str, &str)] = &[')
    for name, node in sorted(rules.items()):
        raw = json.dumps(node, sort_keys=True, separators=(',', ':'))
        rust.append('(' + json.dumps(name) + ',' + json.dumps(raw, ensure_ascii=False) + '),')
    rust.append('];')
    # Field identifiers cannot start with '_', and generated types start with a
    # capital letter: this namespace cannot be captured by schema identifiers.
    py = ['# Generated by codegen/run. DO NOT EDIT.', 'from __future__ import annotations',
          'import dataclasses as _coglet_dataclasses', 'from typing import Any, ClassVar, Literal',
          'import json', 'from .codec import Message', 'SCHEMA = json.loads(' + repr(ir) + ')']
    schema = rust
    rust_blocks = {}
    registry = {}
    for name, node in rules.items():
        rust = []
        variants = node['items'] if node['op'] == 'union' else [node]
        if all(v['op'] == 'record' and 'rest' not in v for v in variants):
            names = []
            for index, variant in enumerate(variants):
                cls = title(name) + (str(index + 1) if len(variants) > 1 else '')
                names.append(cls)
                rust += ['#[derive(Debug, Clone, Serialize, Deserialize)]', '#[serde(deny_unknown_fields)]', '#[allow(non_snake_case)]', f'pub struct {cls} {{']
                py += ['@_coglet_dataclasses.dataclass', f'class {cls}(Message):', f'    _rule: ClassVar[str] = {name!r}']
                fields = sorted(variant['fields'], key=lambda f: f['optional'])
                seen = set()
                for f in fields:
                    rt, pt, key = rust_type(f['type']), python_type(f['type']), f['name']
                    ident = identifier(key)
                    if ident in seen: raise ValueError(f'field identifier collision in {name}: {key!r} -> {ident}')
                    seen.add(ident)
                    if ident != key: rust.append(f'#[serde(rename = {json.dumps(key)})]')
                    if f['optional']:
                        rust.append('#[serde(default, skip_serializing_if = "Option::is_none")]')
                        rt = f'Option<{rt}>'
                        pt += ' | None'
                    rust.append(f'pub {ident}: {rt},')
                    default = 'default=None, ' if f['optional'] else ''
                    py.append(f'    {ident}: {pt} = _coglet_dataclasses.field({default}metadata={{"wire": {key!r}}})')
                rust.append('}')
                rust += [f'impl {cls} {{', 'pub fn to_cbor(&self) -> Result<Vec<u8>, String> {', f'crate::encode_typed({json.dumps(name)}, self)', '}', 'pub fn from_cbor(raw: &[u8]) -> Result<Self, String> {', f'crate::decode_typed({json.dumps(name)}, raw)', '}', '}']
            registry[name] = names
            if len(names) > 1:
                rust += ['#[derive(Debug, Clone, Serialize, Deserialize)]', '#[serde(untagged)]', f'pub enum {title(name)} {{']
                rust += [f'Variant{i+1}({cls}),' for i, cls in enumerate(names)] + ['}']
                py.append(f'{title(name)} = ' + ' | '.join(names))
        else:
            rust.append(f'pub type {title(name)} = {rust_type(node)};')
            py.append(f'{title(name)} = {python_type(node) if node["op"] in ("primitive", "range", "literal", "map", "tuple") else "Any"}')
        rust_blocks[name] = rust
    py += ['RECORDS = {' + ', '.join(repr(k) + ': [' + ', '.join(v) + ']' for k, v in registry.items()) + '}']
    from domains import domain_rules
    rust_files = {'schema.rs': schema}
    for domain, keys in domain_rules(rules).items():
        rust_files[f'types_{domain}.rs'] = ['// Generated by codegen/run. DO NOT EDIT.'] + [
            line for key in keys for line in rust_blocks[key]]
    # Includes preserve the original single module scope and nominal type paths.
    rust_files['mod.rs'] = ['// Generated by codegen/run. DO NOT EDIT.',
                            'use serde::{Deserialize, Serialize};'] + [
        f'include!("{filename}");' for filename in rust_files]
    outputs = {'sdk/surface-python/coglet_surface/generated.py': '\n'.join(py) + '\n'}
    for filename, lines in rust_files.items():
        formatted = subprocess.run(['rustfmt', '--edition', '2024'], input='\n'.join(lines) + '\n', text=True, stdout=subprocess.PIPE, check=True)
        outputs[f'{RUST_GENERATED_DIR}/{filename}'] = formatted.stdout
    from emit_go import generate as generate_go
    outputs.update(generate_go(rules))
    for filename, content in sorted(swift_files.items()):
        outputs[f'{SWIFT_GENERATED_DIR}/{filename}'] = content
    return outputs


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    files = {p.stem: p.read_text() for p in schema_paths(ROOT)}
    rules = parse_files(files)
    from contracts import entries
    generated = generate(rules, entries(ROOT))
    stale = []
    # Only generator-owned paths are eligible for migration/stale cleanup.
    existing_outputs = [ROOT / 'crates/coglet-types/src/generated.rs',
                        ROOT / 'sdk/surface-go/types/generated.go']
    existing_outputs += list((ROOT / RUST_GENERATED_DIR).glob('*.rs'))
    existing_outputs += list((ROOT / 'sdk/surface-go/types').glob('generated_*.go'))
    swift_dir = ROOT / SWIFT_GENERATED_DIR
    if swift_dir.exists():
        existing_outputs += list(swift_dir.iterdir())
    for existing in sorted(existing_outputs):
        rel = str(existing.relative_to(ROOT))
        if existing.is_file() and rel not in generated:
            stale.append(rel)
            if not args.check:
                existing.unlink()
    for path, content in generated.items():
        path = ROOT / path
        if not path.exists() or path.read_text() != content:
            stale.append(str(path.relative_to(ROOT)))
            if not args.check:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
    if args.check and stale: sys.exit('stale generated files: ' + ', '.join(stale))
    print(f'codegen: {len(rules)} CDDL rules; Rust/Python/Go/Swift outputs ' + ('current' if args.check else 'written'))


if __name__ == '__main__': main()
