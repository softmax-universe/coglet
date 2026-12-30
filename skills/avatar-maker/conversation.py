"""Local conversation adapter. Authentication and person ingress belong to the host."""
from make_example import ASSETS
from maker import TOOLS, call
from validate import bear, need


class Conversation:
    """One authenticated owner, one private conversation. Never a global singleton.

    Pass model tool requests to request(); pass ONLY authenticated person-control
    events to select()/undo(). There is deliberately no JSON role/consent flag.
    This adapter commits an authoring choice, not an installed appearance.
    """

    def __init__(self, maker):
        self.maker = maker

    @property
    def tools(self):
        return TOOLS

    def _visual(self, preview):
        if preview is None:
            return None
        from maker import ASSET_NAMES
        header = bear(ASSETS / (ASSET_NAMES[preview['choice']['avatar']] + '.bear'))
        # Resolve sparse color roles against this geometry's original palette.
        return dict(preview, visual={'avatar': preview['choice']['avatar'],
                                    'palette': dict(header['palette'], **preview['swatches'])})

    def state(self):
        current = self.maker.current()
        return dict(current, selected=self._visual(current['selected']))

    def request(self, name, arguments):
        """Existing closed model-tool allowlist; no selection/undo/export route."""
        data = call(self.maker, name, arguments)
        if name == 'avatar_current':
            return {'candidates': [], 'current': self.state()}
        previews = data if isinstance(data, list) else [data]
        return {'candidates': [self._visual(p) for p in previews], 'current': self.state()}

    def select(self, candidate, expected_revision):
        need(isinstance(candidate, str), 'candidate required')
        self.maker.select(candidate, expected_revision)
        return self.state()

    def undo(self, expected_revision):
        self.maker.undo(expected_revision)
        return self.state()
