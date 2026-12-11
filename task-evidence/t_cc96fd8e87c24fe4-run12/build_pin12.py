from pathlib import Path
import subprocess
repo=Path('/home/ubuntu/t_cc96fd8e87c24fe4/repo')
s=(repo/'crates/coglet-hub/examples/pin_run9_link.rs').read_text().replace('a27226fb9f6d62a398c77eb3e0d7d659a9ee054b7a9c46ebec22a7e737e231d4','aba3e1faee834efe227eaab163235fd44b770ed74ae0b00d45b0f8a49cec81b8').replace('34e6f02fdf6746d9708eadb8b01367708dc50f0a1e23a9e77bf2171f0b9cb9ad','9fdc36bee8ca6259f40602418fff63d23891c27d2c6ce6c25286074ebbdaa2d8')
p=repo/'crates/coglet-hub/examples/pin_run12_link.rs';assert not p.exists();p.write_text(s)
subprocess.run(['cargo','build','--release','--locked','-p','coglet-hub','--example','pin_run12_link'],cwd=repo,check=True)
