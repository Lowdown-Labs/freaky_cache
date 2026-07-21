import os
import sys
import numpy as np
import torch
from model import ContentModel

ART = os.path.join(os.path.dirname(__file__), "..", "..", "artifacts")
trace = sys.argv[sys.argv.index("--trace") + 1] if "--trace" in sys.argv else "nasa"
dev = "cuda" if torch.cuda.is_available() else "cpu"
print("device", dev, "trace", trace, flush=True)
ids = np.fromfile(f"{ART}/{trace}.u32.bin", np.uint32)
kb = open(f"{ART}/{trace}.keybytes", "rb").read().split(b"\n")
vb = (
    open(f"{ART}/{trace}.valbytes", "rb").read().split(b"\n")
    if os.path.exists(f"{ART}/{trace}.valbytes")
    else [b""] * len(kb)
)
NUM = int(ids.max()) + 1


def inp(i):
    k = kb[i][:64]
    v = vb[i][:63] if i < len(vb) else b""
    b = k + b"\x00" + v
    a = np.zeros(128, np.uint8)
    bb = b[:128]
    a[: len(bb)] = np.frombuffer(bb, np.uint8)
    return a


X = torch.tensor(np.stack([inp(i) for i in range(NUM)]), dtype=torch.long).to(dev)
print(f"input tensor {tuple(X.shape)} on {dev}", flush=True)

WARM = len(ids) // 3
last = {}
gaps = {}
_sw = set()
seen_warm = []
for t in range(WARM):
    v = int(ids[t])
    if v not in _sw:
        _sw.add(v)
        seen_warm.append(v)
    if v in last:
        gaps.setdefault(v, []).append(t - last[v])
    last[v] = t
reused = [i for i in seen_warm if i in gaps]
oneshot = [i for i in seen_warm if i not in gaps]
rs = np.random.default_rng(1)
if len(oneshot) > 3 * len(reused) + 1:
    oneshot = list(rs.choice(oneshot, size=3 * len(reused) + 1, replace=False))
tr = np.array(reused + oneshot)
raw = np.array(
    [(-np.log1p(np.median(gaps[i])) if i in gaps else -np.log1p(WARM)) for i in tr],
    np.float32,
)
CAP = 40000
if len(tr) > CAP:
    sel = rs.permutation(len(tr))[:CAP]
    tr = tr[sel]
    raw = raw[sel]
score = (raw - raw.mean()) / (raw.std() + 1e-6)
perm = np.random.default_rng(0).permutation(len(tr))
nval = len(tr) // 5
val_idx, trn_idx = perm[:nval], perm[nval:]
tri = torch.tensor(tr[trn_idx], device=dev)
vai = torch.tensor(tr[val_idx], device=dev)
ytr = torch.tensor(score[trn_idx], device=dev)
yva = torch.tensor(score[val_idx], device=dev)
print(
    f"labeled: {len(tr)} keys ({len([i for i in tr if i in gaps])} reused + rest one-shot) of {NUM}",
    flush=True,
)


def pairloss(model, ids_t, y):
    s = model(X[ids_t])
    p = torch.randperm(len(ids_t), device=dev)
    return torch.nn.functional.binary_cross_entropy_with_logits(
        s - s[p], ((y - y[p]) > 0).float()
    )


def run(d, depth, lr, epochs=120):
    torch.manual_seed(0)
    m = ContentModel(d=d, depth=depth).to(dev)
    opt = torch.optim.Adam(m.parameters(), lr=lr)
    for _ in range(epochs):
        opt.zero_grad()
        pairloss(m, tri, ytr).backward()
        opt.step()
    with torch.no_grad():
        vl = pairloss(m, vai, yva).item()
    return m, vl, m.param_count()


best = None
for d, depth in [(16, 1), (32, 2), (48, 3)]:
    for lr in [1e-3, 3e-3]:
        _, vl, pc = run(d, depth, lr, epochs=120)
        print(f"d={d} depth={depth} lr={lr}: valloss={vl:.4f} params={pc}", flush=True)
        if (
            best is None
            or vl < best[1] - 0.01
            or (abs(vl - best[1]) < 0.01 and pc < best[3])
        ):
            best = (f"d{d}_depth{depth}_lr{lr}", vl, (d, depth, lr), pc)
print("CHOSEN:", best[0], "valloss", round(best[1], 4), "params", best[3], flush=True)
(d, depth, lr) = best[2]
model, _, _ = run(d, depth, lr, epochs=300)
torch.save(
    {"d": d, "depth": depth, "state": model.state_dict()}, f"{ART}/{trace}.content.pt"
)
with torch.no_grad():
    cs = (
        torch.cat([model(X[s : s + 16384]) for s in range(0, NUM, 16384)]).cpu().numpy()
    )
cs = (cs - cs.mean()) / (cs.std() + 1e-6)
cs.astype("<f4").tofile(f"{ART}/{trace}.cscore")
print(
    f"wrote {trace}.content.pt (params {model.param_count()}) + {trace}.cscore",
    flush=True,
)
