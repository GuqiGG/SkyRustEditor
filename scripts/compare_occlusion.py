"""Compare real-query output against forced-visible control at fixed camera/time."""
import json
from pathlib import Path
import sys
import numpy as np
from PIL import Image
root = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/occlusion')
report = json.loads((root / 'report.json').read_text(encoding='utf-8'))
rows = []
for view in report['views']:
    name = view['name']
    a = np.asarray(Image.open(root / f'{name}-visible.png').convert('RGB')).astype(np.int16)[120:-120, 80:-80]
    b = np.asarray(Image.open(root / f'{name}-real.png').convert('RGB')).astype(np.int16)[120:-120, 80:-80]
    delta = np.abs(a-b)
    visible = view['visible']; real = view['real']
    rows.append(dict(name=name, mae=float(delta.mean()), changed_gt8=float((delta.max(axis=2)>8).mean()),
                     visible_draws_per_frame=visible['draws']/max(visible['frames'],1),
                     real_draws_per_frame=real['draws']/max(real['frames'],1),
                     visible_uploads_per_frame=visible['uploads']/max(visible['frames'],1),
                     real_uploads_per_frame=real['uploads']/max(real['frames'],1)))
(root/'comparison.json').write_text(json.dumps(rows,indent=2),encoding='utf-8')
print(json.dumps(rows,indent=2))
