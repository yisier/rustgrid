# Redis

Redis 连接也使用同一套对象列表，只是编号数据库里存放的是键命名空间而不是表；每个键再打开自己的页面。

![Redis 键列表与命名空间文件夹](./assets/zh/redis-keys.png)

## 浏览键

- 在连接树中双击 **Redis** 即可连接。树中列出 `db0` 到 `db15`（取决于服务器的 `databases` 配置），每个数据库行带有键数量。
- 展开数据库会显示 **命名空间**（第一个 `:` 之前的前缀）及其数量；数据库行本身就是全部键的视图。
- 键表固定使用详细布局：**分组**、**键名**、**类型**、**TTL**、**内存** 和一行的 **值** 预览。字符串用 `GETRANGE` 只读取开头，因此几 MB 的值不会为了填一格而整段传输。
- **搜索 Key** 按名称过滤，每个表头都可排序。工具栏提供 **新建键**、**删除**、**设置 TTL** 和 **刷新**，旁边显示当前命名空间。
- 不带 `:` 的键也会归入一个分组；数据库行显示该编号下的全部键。

## 键页面

字符串和 ReJSON 键有 RAW / JSON 切换和一块大编辑区：

![字符串键的 RAW 模式](./assets/zh/redis-string.png)

- **JSON** 会对能解析为 JSON 的字符串做格式化和语法着色；无法解析时退回 RAW 并给出提示。`103L` 这类 Java long 字面量也可以识别。
- 字符串保存时，服务器支持的话使用 `SET ... KEEPTTL`（Redis 6+）；旧服务器上 RustGrid 会在写入前后保存并恢复 TTL。
- hash、list、set、zset 和 stream 键使用 Field/Value、Index/Value、Member、Member/Score 或 ID/Field/Value 表格，并提供 **添加字段**、**删除选中**、**保存修改** 和 **刷新**。每次编辑都走键自己的命令（`HSET`、`LSET`、`SADD`、`ZADD`、`HDEL`、`SREM`、`ZREM`、`UNLINK`）。
- stream 和 ReJSON 键是只读的：Redis 5 的 stream 可以浏览但不能改写，ReJSON 模块的值按 JSON 显示。

![hash 键页面](./assets/zh/redis-hash.png)

## 查询标签

查询编辑器每行执行一条 Redis 命令，每条命令一个结果网格。连接会在客户端跟踪 `SELECT` 这类状态；会破坏共享多路连接的命令（`SELECT`/`AUTH`、`MULTI`、阻塞命令、`SHUTDOWN`）会被拒绝执行。编辑器会补全 Redis 命令和键名。

::: tip 版本
RustGrid 使用 RESP2，因此从 Redis 2.8 到 7.x 都可用。`MEMORY USAGE`、`UNLINK` 和 `PTTL` 需要 4.0，stream 需要 5.0，ACL 需要 6.0；旧服务器上不支持的操作会隐藏，而不是到最后才报错。
:::
