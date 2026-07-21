import os
import sys
import json
import struct
import numpy as np
import torch
from model import ContentModel

ART = os.path.join(os.path.dirname(__file__), "..", "..", "artifacts")
trace = (
    sys.argv[sys.argv.index("--trace") + 1] if "--trace" in sys.argv else "realistic"
)

ckpt = torch.load(f"{ART}/{trace}.content.pt", map_location="cpu")
d, depth = ckpt["d"], ckpt["depth"]
m = ContentModel(d=d, depth=depth)
m.load_state_dict(ckpt["state"])
m.eval()

kb = open(f"{ART}/{trace}.keybytes", "rb").read().split(b"\n")
vb = (
    open(f"{ART}/{trace}.valbytes", "rb").read().split(b"\n")
    if os.path.exists(f"{ART}/{trace}.valbytes")
    else [b""] * len(kb)
)
ids = np.fromfile(f"{ART}/{trace}.u32.bin", np.uint32)
NUM = int(ids.max()) + 1


def inp(i):
    k = kb[i][:64]
    v = vb[i][:63] if i < len(vb) else b""
    b = k + b"\x00" + v
    a = np.zeros(128, np.uint8)
    bb = b[:128]
    a[: len(bb)] = np.frombuffer(bb, np.uint8)
    return a


X = torch.tensor(np.stack([inp(i) for i in range(NUM)]), dtype=torch.long)

with torch.no_grad():
    raw_fp32 = torch.cat([m(X[s : s + 16384]) for s in range(0, NUM, 16384)]).numpy()
out_mean, out_std = float(raw_fp32.mean()), float(raw_fp32.std() + 1e-6)


def q8(w):
    w = w.detach().numpy().astype(np.float32)
    s = float(np.abs(w).max() / 127.0 + 1e-12)
    return np.clip(np.round(w / s), -127, 127).astype(np.int8), s


buf = bytearray()
buf += b"FELAW1\0\0"
buf += struct.pack("<III", d, depth, 128)
buf += struct.pack("<ff", out_mean, out_std)


def put_tensor(w):
    q, s = q8(w)
    buf.extend(struct.pack("<f", s))
    buf.extend(q.tobytes())


def put_f32(t):
    buf.extend(t.detach().numpy().astype("<f4").tobytes())


put_tensor(m.emb.weight)

for c in m.mix:
    put_tensor(c.weight)
    put_f32(c.bias)

lin1, lin2 = m.head[0], m.head[2]
put_tensor(lin1.weight)
put_f32(lin1.bias)
put_tensor(lin2.weight)
put_f32(lin2.bias)
open(f"{ART}/content.felaw", "wb").write(buf)
print(
    f"wrote content.felaw: {len(buf):,} bytes  (d={d} depth={depth} params={m.param_count()})"
)


def deq(w):
    q, s = q8(w)
    return torch.tensor(q.astype(np.float32) * s).reshape(w.shape)


with torch.no_grad():
    mq = ContentModel(d=d, depth=depth)
    mq.emb.weight.copy_(deq(m.emb.weight))
    for cq, c in zip(mq.mix, m.mix):
        cq.weight.copy_(deq(c.weight))
        cq.bias.copy_(c.bias)
    mq.head[0].weight.copy_(deq(lin1.weight))
    mq.head[0].bias.copy_(lin1.bias)
    mq.head[2].weight.copy_(deq(lin2.weight))
    mq.head[2].bias.copy_(lin2.bias)
    raw_int8 = torch.cat([mq(X[s : s + 16384]) for s in range(0, NUM, 16384)]).numpy()


def spearman(a, b):
    ra = np.argsort(np.argsort(a))
    rb = np.argsort(np.argsort(b))
    return float(np.corrcoef(ra, rb)[0, 1])


rc = spearman(raw_fp32, raw_int8)
print(f"int8-vs-fp32 rank correlation: {rc:.4f}  (need >= 0.98)")
assert rc >= 0.98, "int8 quantization eroded ranking too much"

sel = np.random.default_rng(0).choice(NUM, size=40, replace=False)
fix = []
for i in sel:
    z = (float(raw_int8[i]) - out_mean) / out_std
    fix.append({"bytes": [int(x) for x in inp(int(i))], "z": z})
json.dump(
    {"trace": trace, "d": d, "depth": depth, "fixture": fix},
    open(f"{ART}/parity.json", "w"),
)
print(f"wrote parity.json ({len(fix)} keys) for the Rust parity test")
