from pathlib import Path
p=Path(__file__).parent
raw=(p/'tree.rs').read_text(); marker='/// `git archive --format=tar`'
p.joinpath('tree_integrity.rs').write_text(raw[:raw.index(marker)])
print('Retained exact tree.rs prefix through commit(); omitted policy/archive-dependent remainder only.')
