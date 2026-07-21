import os
import numpy as np

ART = os.path.join(os.path.dirname(__file__), "..", "..", "artifacts")
os.makedirs(ART, exist_ok=True)
rng = np.random.default_rng(9)
T = 800_000


def kv(kind, i):
    if kind == "hot":
        return (
            f"views/products/{i}-2026".encode(),
            b"<div class=product-page>" + b"x" * 40,
        )
    if kind == "trend":
        return (
            f"fragment/trending/{i}".encode(),
            b"<section id=trending-now>" + b"h" * 40,
        )
    if kind == "warm":
        return (f"config/settings/{i}".encode(), b'{"flag":true,"ttl":3600}')
    if kind == "session":
        return (f"user:{i}:session".encode(), b'{"uid":%d,"cart":[...]}' % i)
    if kind == "oneshot_api":
        return (f"api/v1/search/{i:012x}".encode(), b'{"results":[...],"page":1}')
    if kind == "oneshot_query":
        return (f"query:{i:012x}".encode(), b"ActiveRecord::Result 0 rows")


N_hot, N_trend, N_warm, N_sess = 300, 30, 3000, 60000
hot_pop = 1.0 / np.arange(1, N_hot + 1) ** 1.05
hot_pop /= hot_pop.sum()
warm_pop = 1.0 / np.arange(1, N_warm + 1) ** 1.1
warm_pop /= warm_pop.sum()
sess_cursor = 0
keys = []
i_api = 0
i_q = 0
for t in range(T):
    r = rng.random()
    if r < 0.18:
        keys.append(kv("hot", int(rng.choice(N_hot, p=hot_pop))))
    elif r < 0.24:
        keys.append(kv("trend", int(rng.integers(N_trend))))
    elif r < 0.36:
        keys.append(kv("warm", int(rng.choice(N_warm, p=warm_pop))))
    elif r < 0.58:
        keys.append(kv("session", int(rng.integers(60000))))
    elif r < 0.80:
        keys.append(("__api__", i_api))
        i_api += 1
    else:
        keys.append(("__q__", i_q))
        i_q += 1

mat = []
for k in keys:
    if k[0] == "__api__":
        mat.append(kv("oneshot_api", k[1]))
    elif k[0] == "__q__":
        mat.append(kv("oneshot_query", k[1]))
    else:
        mat.append(k)
id_of = {}
ids = np.empty(T, np.uint32)
kb = []
vb = []
for t, (k, v) in enumerate(mat):
    j = id_of.get(k)
    if j is None:
        j = len(id_of)
        id_of[k] = j
        kb.append(k)
        vb.append(v[:64])
    ids[t] = j
ids.tofile(os.path.join(ART, "realistic.u32.bin"))
open(os.path.join(ART, "realistic.keybytes"), "wb").write(b"\n".join(kb) + b"\n")
open(os.path.join(ART, "realistic.valbytes"), "wb").write(
    b"\n".join(v.replace(b"\n", b" ") for v in vb) + b"\n"
)

seen = set()
r = 0
once = 0
cnt = {}
for v in ids:
    v = int(v)
    cnt[v] = cnt.get(v, 0) + 1
    if v in seen:
        r += 1
    seen.add(v)
one_shot_keys = sum(1 for c in cnt.values() if c == 1)
print(f"realistic: {T:,} accesses, {len(kb):,} unique keys")
print(f"  reuse rate: {r / T:.3f}  (vs NASA 0.97 toy)")
print(
    f"  one-hit-wonders: {one_shot_keys:,}/{len(kb):,} = {one_shot_keys / len(kb):.1%} of keys accessed exactly once"
)
