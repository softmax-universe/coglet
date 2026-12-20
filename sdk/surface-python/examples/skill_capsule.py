"""Executable, explicitly invoked offline capsule trial; no dispatch or I/O APIs."""
import json
from coglet_surface.skill_capsule import compile_skill_capsule


def encode(value):
    return json.dumps(value, ensure_ascii=False).encode('utf-8')


def recording():
    """Synthetic successful archive for demonstration, not authenticated evidence."""
    before = {'available': 'oak', 'selected': None, 'staged': None, 'ready': True}
    selected = dict(before, selected='oak')
    staged = dict(selected, staged='oak')
    return {
        'sourceSkill': 'sha256:' + 'a' * 64,
        'parameters': {'item': 'string'}, 'bindings': {'item': 'oak'},
        'steps': [
            {'region': {
                'op': 'inventory.select', 'args': {'record': {'item': {'param': 'item'}}},
                'pre': [{'path': ['available'], 'equals': {'param': 'item'}},
                        {'path': ['ready'], 'equals': {'literal': True}}],
                'writes': [{'path': ['selected'], 'value': {'param': 'item'}}],
                'post': [{'path': ['selected'], 'equals': {'param': 'item'}}]},
             'recorded': {'args': {'item': 'oak'}, 'before': before, 'after': selected}},
            {'region': {
                'op': 'inventory.stage', 'args': {'record': {'item': {'state': ['selected']}}},
                'pre': [{'path': ['selected'], 'equals': {'param': 'item'}}],
                'writes': [{'path': ['staged'], 'value': {'state': ['selected']}}],
                'post': [{'path': ['staged'], 'equals': {'param': 'item'}}]},
             'recorded': {'args': {'item': 'oak'}, 'before': selected, 'after': staged}},
        ],
        'residual': {'op': 'llm.complete', 'instructions':
                     'Reconsider the source skill using the current inventory observation.'},
    }


def main():
    capsule = compile_skill_capsule(encode(recording()))
    initial = {'available': 'birch', 'selected': None, 'staged': None, 'ready': True}
    result = capsule.replay(encode({'item': 'birch'}), encode(initial))
    assert result.status == 'completed' and result.residual is None
    assert result.state['staged'] == 'birch' and len(result.actions) == 2
    print(result.status, result.state['staged'], len(result.actions))
    refused = capsule.replay(encode({'item': 'birch'}), encode(dict(initial, ready=False)))
    assert refused.status == 'residual' and not refused.actions
    assert refused.residual is not None
    assert refused.residual.source_skill == recording()['sourceSkill']
    print(refused.status, refused.residual.reason, refused.residual.region)
    # Only data returned. Caller chooses fallback and revalidates current grants
    # before any separate effect/model invocation; this example does neither.


if __name__ == '__main__':
    main()
