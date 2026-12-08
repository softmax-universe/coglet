import sys
from pathlib import Path
sys.path.insert(0, str(Path.cwd() / 'coglets/browser-work'))
from check import build, ROOT
browser = build()
face = build(guest=ROOT/'coglets/face', name='coglet_face', max_memory=67108864, qualified='face-work-qualified')
print(browser, face)
