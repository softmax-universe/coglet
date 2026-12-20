import json

import pytest

from stand_in import TOKEN, RelayStandIn


@pytest.fixture
def relay():
    stand_in = RelayStandIn()
    yield stand_in
    stand_in.close()


@pytest.fixture
def bootstrap(tmp_path, relay):
    path = tmp_path / 'workspace.json'
    path.write_text(json.dumps(dict(workspace_id='0' * 8 + '-0000-4000-8000-' + '0' * 12,
                                    credential=TOKEN, platform_url=relay.url)))
    return path
