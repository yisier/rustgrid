# Redis

A Redis connection is browsed through the same object list as a SQL database, but a numbered database holds key namespaces instead of tables. Every key then opens on its own page.

![The Redis key list with namespace folders](./assets/en/redis-keys.png)

## Browse keys

- Double-click **Redis** in the connection tree to connect. The tree lists `db0` through `db15` (the server's `databases` setting), and each database row carries its key count.
- Expanding a database shows its **namespaces** — the prefixes before the first `:` — with a count per prefix. The database row itself is the all-keys view.
- The key table always uses the detailed layout: **Group**, **Key**, **Type**, **TTL**, **Memory** and a one-line **Value** preview. A string's preview is read with `GETRANGE`, so a multi-megabyte value never travels just to fill the cell.
- **Search Key** filters by key name, and every header sorts. The toolbar offers **New Key**, **Delete**, **Set TTL** and **Refresh**; the active namespace is shown beside them.
- Keys that are not `:`-separated still appear under a single group, and the database row shows every key of that number.

## Key pages

String and ReJSON keys get the RAW / JSON switch and a large editor:

![A string key in RAW mode](./assets/en/redis-string.png)

- **JSON** pretty-prints and syntax-colours a string that parses as JSON; invalid JSON falls back to RAW with a warning. Java long literals such as `103L` are accepted.
- A string edit writes `SET ... KEEPTTL` where the server supports it (Redis 6+); on older servers RustGrid saves and restores the TTL around the write.
- Hash, list, set, sorted set and stream keys use a Field/Value, Index/Value, Member, Member/Score or ID/Field/Value table with **Add Field**, **Delete Selected**, **Save Changes** and **Refresh**. Each edit goes back through the key's own command (`HSET`, `LSET`, `SADD`, `ZADD`, `HDEL`, `SREM`, `ZREM`, `UNLINK`).

![A hash key page](./assets/en/redis-hash.png)

- A key rename or TTL change is part of the key header; deleting the last member deletes the key, as Redis itself does.
- Streams and ReJSON keys are read-only: Redis 5 streams can be browsed but not rewritten, and a ReJSON module's value is shown as JSON.

## Query tab

The query editor runs one Redis command per line and shows one result grid per command. The connection tracks `SELECT` and `USE`-like state client-side, and commands that would break a shared multiplexed connection (`SELECT`/`AUTH`, `MULTI`, blocking commands, `SHUTDOWN`) are refused. The editor completes Redis commands and key names.

::: tip Versions
RustGrid speaks RESP2, so it works from Redis 2.8 through 7.x. `MEMORY USAGE`, `UNLINK` and `PTTL` need 4.0, streams 5.0 and ACL 6.0. On older servers the unsupported actions are hidden rather than failing at the end.
:::
