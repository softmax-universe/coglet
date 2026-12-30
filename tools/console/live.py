"""Project an explicit private router export; never open router databases/WALs."""
import json
import os
import re
import stat
import time
from pathlib import Path
from schema import parse, strict

LIMIT = 2 * 1024 * 1024
ID = re.compile(r'[0-9a-f]{64}')
COGLET = re.compile(r'coglet:[0-9a-f]{64}')


def surface_position(order):
    """Where a device's surface goes, by its order among that device's surfaces.

    Eight cells do not overlap. They fill from the bottom right; the top left cell
    belongs to the runtime. Later surfaces reuse the cells, stepped right and up
    so that part of each card stays visible, for up to 32 distinct positions;
    after that positions repeat.
    """
    layer, cell = divmod(order, 8)
    row, column = divmod(cell, 3)
    step = layer % 4
    return dict(x=450-210*column+20*step, y=300-120*row-10*step)


# (row, column) cells for coglet and device cards, left to right and top to bottom.
COGLET_CELLS = tuple((row, column) for row in range(3) for column in range(3))
# The traffic card covers the bottom left cell of the world view.
DEVICE_CELLS = tuple(cell for cell in COGLET_CELLS if cell != (2, 0))


def grid_position(order, cells):
    """Where a card goes, by its order in its runtime or in the world view.

    Later cards reuse the cells, stepped right and up so that part of each card
    stays visible.
    """
    layer, cell = divmod(order, len(cells))
    row, column = cells[cell]
    return dict(x=30+210*column+20*layer, y=45+130*row-10*layer)


def known(source, *keys):
    """The router's telemetry numbers that are usable, by name.

    These fields are optional and null when unmeasured. A missing or unusable
    value is left out, never shown as 0. The upper bound is the topology schema's.
    """
    if not isinstance(source, dict):
        return {}
    return {k: source[k] for k in keys if type(source.get(k)) in (int, float) and 0 <= source[k] <= 1e15}


def coglet_metrics(target):
    metrics = known(target.get('usage'), 'tokens_per_min')
    latency = target.get('turn_latency')
    rolling = latency.get('rolling') if isinstance(latency, dict) else None
    summary = rolling.get('submit_to_first_reply_ms') if isinstance(rolling, dict) else None
    # Percentiles over the router's retained turns; without a sample they say nothing.
    reply = known(summary, 'count', 'p50', 'p95')
    if reply.get('count', 0) > 0 and len(reply) > 1:
        metrics['submit_to_first_reply_ms'] = reply
    return metrics


class LiveExport:
    def __init__(self, path):
        # Do not resolve symlinks: open must refuse them, including substitutions.
        self.path = Path(path).absolute()

    def snapshot(self):
        fd = os.open(self.path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, 'rb') as stream:
            meta = os.fstat(stream.fileno())
            if not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid() or meta.st_mode & 0o077 or meta.st_size > LIMIT:
                raise ValueError('Export must be a private owner-held regular file')
            raw = stream.read(LIMIT + 1)
        if len(raw) > LIMIT:
            raise ValueError('Export exceeds bound')
        value = strict(raw)
        if not isinstance(value, dict):
            raise ValueError('Export must be an object')
        now = time.time()
        if value.get('version') != 1 or type(value.get('published_at')) is not int or not -2 <= now-value['published_at'] <= 8:
            raise ValueError('Live export stale or invalid')
        if 'error' in value:
            raise ValueError('Router metadata unavailable')
        result = self.project(value)
        # The existing offline schema remains the renderer's contract.
        parse(json.dumps(result['topology'], separators=(',', ':')).encode())
        return result

    def project(self, value):
        hub, targets = value.get('hub'), value.get('targets')
        if not isinstance(hub, str) or not ID.fullmatch(hub) or not isinstance(targets, list) or not 1 <= len(targets) <= 16:
            raise ValueError('Invalid router identity/target bound')
        session = value.get('session')
        if not isinstance(session, str) or not ID.fullmatch(session):
            raise ValueError('Invalid producer session')
        nodes: list[dict] = [dict(id='world', kind='world', label='Live router', children=[], position=dict(x=0,y=0))]
        process = known(value.get('process'), 'cpu_pct', 'rss_bytes')
        if process:
            nodes[0]['metrics'] = process
        devices, seen, events = {}, set(), []
        for i, target in enumerate(targets):
            if not isinstance(target, dict):
                raise ValueError('Invalid target record')
            coglet, device = target.get('coglet'), target.get('device')
            if not isinstance(coglet, str) or not COGLET.fullmatch(coglet) or coglet in seen or not isinstance(device, str) or not ID.fullmatch(device) or type(target.get('connected')) is not bool:
                raise ValueError('Invalid target identity/binding')
            seen.add(coglet)
            runtime = 'runtime:'+device
            if device not in devices:
                devices[device] = len(devices)
                nodes[0]['children'].append(device)
                nodes.extend([dict(id=device,kind='device',label=device[:12],children=[runtime],position=grid_position(devices[device],DEVICE_CELLS)),dict(id=runtime,kind='runtime',label='Runtime '+device[:8],children=[],position=dict(x=35,y=60))])
            host = next(n for n in nodes if n['id']==runtime)
            host['children'].append(coglet)
            logs = 'Not requested: use Read log tail (explicit authorized observation)'
            state = target.get('status')
            lifecycle = state.get('state') if isinstance(state,dict) else None
            nodes.append(dict(id=coglet,kind='coglet',label=coglet[7:19],children=[],position=grid_position(len(host['children'])-1,COGLET_CELLS),status=lifecycle if lifecycle in ('running','stopped') else 'unknown',connection='connected' if target['connected'] else 'disconnected',state=state if isinstance(state,dict) else 'unknown: fresh health not available',logs=logs,metrics=coglet_metrics(target)))
            observed = target.get('events')
            if not isinstance(observed,list) or len(observed)>64:
                raise ValueError('Invalid event bound')
            for event in observed:
                if not isinstance(event,dict) or event.get('target') != coglet or not isinstance(event.get('source'),str) or not re.fullmatch(r'(?:surface|coglet|hub):[0-9a-f]{64}',event['source']) or not isinstance(event.get('kind'),str) or len(event['kind'])>256 or not isinstance(event.get('seq'),str) or not re.fullmatch(r'[0-9]{1,20}',event['seq']) or int(event['seq'])>2**64-1 or not isinstance(event.get('correlation_id'),str) or not re.fullmatch(r'[0-9a-f]{32}',event['correlation_id']):
                    raise ValueError('Invalid event metadata')
                events.append(event)
                if event['source'].startswith('surface:') and not any(n['id']==event['source'] for n in nodes):
                    owner = next(n for n in nodes if n['id']==device)
                    # The owner's children are its runtime, then its surfaces.
                    nodes.append(dict(id=event['source'],kind='surface',label=event['source'][:24],children=[],position=surface_position(len(owner['children'])-1),description='Authenticated event source; no remote preview'))
                    owner['children'].append(event['source'])
        presence = dict(known=False,attention=None,present=[],limit=0)
        p = value.get('presence')
        if isinstance(p,dict) and p.get('cogent')=='hub:'+hub:
            attention, present = p.get('attention'), p.get('present')
            # Objects and arrays cannot be identities; they would fail the set lookups below.
            if isinstance(attention,(dict,list)):
                raise ValueError('Invalid presence record')
            if attention in seen and isinstance(present,list):
                if any(isinstance(member,(dict,list)) for member in present):
                    raise ValueError('Invalid presence record')
                if set(present) <= seen:
                    if 'limit' not in p:
                        raise ValueError('Invalid presence record')
                    presence = dict(known=True,attention=attention,present=present,limit=p['limit'])
        edges = []
        identities = {n['id'] for n in nodes}
        for source,target in sorted({(e['source'],e['target']) for e in events if e['source'] in identities}):
            edges.append(dict(id='flow-'+str(len(edges)),source=source,target=target,flow='idle',label='Observed router delivery'))
        traffic = [n['id'] for n in nodes if n['kind'] in ('surface','coglet')]
        nodes.append(dict(id='traffic',kind='assembly',label='Observed traffic',children=traffic,position=dict(x=30,y=320)))
        nodes[0]['children'].append('traffic')
        topology = dict(schemaVersion=1,title='Console · live router '+hub[:12],root='world',nodes=nodes,edges=edges,presence=presence,layout={'regions':[dict(id='live-world',node='world',x=30,y=40),dict(id='live-traffic',node='traffic',x=790,y=40)]+[dict(id='live-'+str(i),node='runtime:'+device,x=30+760*i,y=570) for device,i in devices.items()]})
        return dict(topology=topology,events=events,session=session,hub=hub,published_at=value['published_at'],presence_revision=str(p.get('revision')) if presence['known'] else None)