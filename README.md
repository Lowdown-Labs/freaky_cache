# FREAKY

A small cache written in Rust that speaks the Redis wire protocol. It speaks
enough of the RESP protocol that existing Redis clients work unchanged, and
it decides what to evict with a learned per key score instead of plain LRU.

Why did we build this? Backend engineers always joke that "2 things are hard,
naming and cache invalidation" - after we attended ML Sys 2026 we saw the buzz
around "intelligent systems" and were motivated to work our AI into actual
systems in the world.

Could we build an AI powered system that makes cache eviction easier? Could
we train a tiny performant forecaster that embeds with the cache system, no
network calls, and boosts performance a good bit on helping evictions in
real data? IE could we apply the Lowdown Labs Efficient AI mental
architecture to the caching problem?

We think so! Generally our approach to software is that we don't like knobs
and configuring of things. We just wanted a forecaster model to learn from
the non-causal oracle, Belady's OPT-MIN algorithm - to see how far we could
get at using byte level data to determine what to evict.

It seemed to work pretty well on a production shaped trace (~50% key reuse,
lots of one hit wonders), measured against the offline Belady optimum:

| Cache size | Redis LRU | FREAKY | Belady (optimal) | Gap to optimal closed |
|-----------:|----------:|-------:|-----------------:|----------------------:|
| 2,000      | 57.5%     | 66.4%  | 76.6%            | 47%                   |
| 6,000      | 64.8%     | 70.2%  | 84.5%            | 27%                   |

FREAKY recovers roughly a quarter to a half of the hit rate that plain LRU
leaves on the table versus a perfect "clairvoyant" cache. After we figured
that out it seemed natural to just make a faster version of Redis that uses
the same wire protocol so it was easier to integrate, with a nice minimal
feature set.

Anyway, this is a cache and not a datastore. A miss returns NULL; FREAKY
never reads through on its own or writes back to anything behind it. The
only required setting is the memory budget - how much do you want cached!?!

Supported commands: `GET` `SET` `DEL` `EXISTS` `TTL` `EXPIRE` `MGET` `INCR`
`PING` `INFO` `BGSAVE` `SAVE`.

# Build and run

From source:

```sh
cargo build --release
./target/release/freakyd            # listens on 127.0.0.1:6969 (it's FREAKY after all!)
```

With Docker:

```sh
docker build -t freaky .
docker run --rm -p 6969:6969 freaky
```

Then talk to it with any Redis client:

```sh
redis-cli -p 6969 SET greet hi
redis-cli -p 6969 GET greet
redis-cli -p 6969 GET missing     # (nil)
redis-cli -p 6969 INFO            # hit rate, keys, memory
```

The native binary binds loopback by default. The Docker image binds
`0.0.0.0:6969` so the published port works; set `FREAKY_BIND` to change
either.

# Eviction

Every key gets a keep score. The main term is a hazard score from recency
and frequency, which on its own beats LRU, LFU and W-TinyLFU against the
offline Belady optimum.

On top of that there is a 5.8KB byte level model that scores a key from its
bytes, the literal content, catching likely one shot keys a bit better. It
runs on a background thread not under a shard lock or in the hot path, and
each key's score is cached and reused. It is on by default; set
`FREAKY_CONTENT_MODEL=off` for hazard score only mode.

Scores are best effort under a per refresh memory budget. Keys past the
budget fall back to hazard only until a later pass, so turning the model on
never makes hit rate worse.

# Snapshots

`BGSAVE` writes the live keyspace to a binary `.felakv` file. It clones each
shard's keys and refcounts its values under a brief lock, then serializes
and renames on a background thread, so the server keeps serving. There is no
reload on startup; the dump is for backups and analysis, not for restoring
warm state.

```sh
redis-cli -p 6969 BGSAVE
redis-cli -p 6969 SAVE                 # synchronous
redis-cli -p 6969 BGSAVE /backups/cache.felakv
```

Read a dump with `freaky-export`:

```sh
freaky-export cache.felakv --stats
freaky-export cache.felakv --verify              # exit 0 ok, 1 corrupt
freaky-export cache.felakv --export ndjson | jq 'select(.freq==1)'
```

Each NDJSON record has the key, value (or `value_b64` for binary), TTL, keep
score, content score and frequency.

# Horizontal scaling

`freaky-router` consistent hashes each key onto one of several `freakyd`
nodes and forwards the request. Losing a node means cache misses that
repopulate from your backing store, so there is no replication or consensus
to run. Routers are stateless, so run several behind a load balancer.

```sh
FREAKY_NODES=host1:6969,host2:6969,host3:6969 ./target/release/freaky-router
```

`docker-compose.yml` has a runnable three shard example.

# Config

`freakyd`:

| Variable | Default | Meaning |
|---|---|---|
| `FREAKY_BIND` | `127.0.0.1:6969` | Listen address |
| `FREAKY_BUDGET_MB` | `256` | Memory budget |
| `FREAKY_SHARDS` | CPU count | Internal store shards |
| `FREAKY_CONTENT_MODEL` | on | `off` for hazard only, `embedded`, or a path to a `.felaw` model |
| `FREAKY_CONTENT_BUDGET` | `256` | Keys scored per shard per refresh |
| `FREAKY_REFRESH_MS` | `500` | Keep score refresh interval |
| `FREAKY_DUMP_PATH` | `freaky.felakv` | Default path for BGSAVE/SAVE |
| `FREAKY_DUMP_INTERVAL_MS` | `0` | Background snapshot interval, 0 disables |

`freaky-router`:

| Variable | Default | Meaning |
|---|---|---|
| `FREAKY_ROUTER_BIND` | `127.0.0.1:6380` | Listen address |
| `FREAKY_NODES` | required | Comma separated `host:port` backends |

# Speed

Pipelined `redis-benchmark` on loopback, both at defaults: SET around 2M
ops/s (a bit ahead of Redis, since the store shards across cores), GET and
INCR tied with Redis at the benchmark's ceiling with lower p50. The release
binary is about 0.57MB.

FREAKY does not implement Redis inline commands, so `redis-benchmark`'s
`PING_INLINE` mode does not work but array protocol clients are fine.

# License

MIT or Apache-2.0, your choice :)
