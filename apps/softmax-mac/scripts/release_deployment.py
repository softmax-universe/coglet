"""Explicit, nonsecret per-release managed MCP deployment selection."""
import hashlib
from pathlib import Path
import re

# Reviewed deployment owner selection. Other RCs and all stable releases stay
# unconfigured. A later acceptance release must explicitly update this mapping.
DEPLOYMENTS = {'softmax-mac-v0.0.1-rc16': 'adr0049-acceptance',
               'softmax-mac-v0.0.1-rc17': 'adr0049-acceptance',
               'softmax-mac-v0.0.1-rc18': 'adr0049-acceptance'}


def install_mcp_deployment(app, tag, deployments=None):
    """Copy trusted source bytes BEFORE the outer app seal, never enroll secrets.

    Reject a pre-existing resource even for unconfigured releases: a reused
    archive must not silently carry a previous deployment into a stable build.
    Native MCPDeploymentAuthority remains the authoritative schema/pin validator.
    """
    destination = Path(app)/'Contents/Resources/mcp-deployment.v1.json'
    if destination.exists() or destination.is_symlink():
        raise ValueError('Archive already contains an MCP deployment')
    profile = DEPLOYMENTS.get(tag)
    if profile is None:
        return None
    if not re.fullmatch(r'softmax-mac-v\d+\.\d+\.\d+-(?:rc|beta)\d+', tag):
        raise ValueError('Managed acceptance deployment requires an explicit prerelease')
    base = Path(deployments) if deployments is not None else Path(__file__).resolve().parents[1]/'deployments'
    source = base/profile/'mcp-deployment.v1.json'
    if source.is_symlink() or not source.is_file():
        raise ValueError('Missing regular managed deployment resource')
    data = source.read_bytes()
    if not 0 < len(data) <= 65_536:
        raise ValueError('Managed deployment resource exceeds the native bound')
    destination.parent.mkdir(parents=True, exist_ok=True)
    with destination.open('xb') as stream:
        stream.write(data)
    return {'profile': profile, 'sha256': hashlib.sha256(data).hexdigest()}
