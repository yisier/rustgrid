# 支持的引擎

RustGrid 提供多个原生驱动和一个通用 ODBC 驱动，全部共用同一套界面。每个驱动声明自己支持的能力，因此引擎做不到的操作会直接隐藏，而不是到最后才失败。

![新建连接时选择数据库类型](./assets/zh/engines.png)

## 引擎与能力

| 连接类型 | 服务端版本 | 提供的能力 |
| --- | --- | --- |
| **MySQL / MariaDB** | MySQL 5.1+ / MariaDB 10.0+ | 表、视图、存储函数和过程、账户与权限、序列（仅 MariaDB）、表设计器和 `.rgbak` 备份。 |
| **PostgreSQL** | 9.3+ | 模式、表、视图、函数 / 过程、序列、角色与 ACL、表设计器、扩展管理和备份。对象名带模式限定。 |
| **SQL Server** | 2008 R2+ | 模式、表、视图、过程 / 函数、序列（2012+）、登录名与角色、表设计器和备份。Windows 构建支持 Windows 身份验证。 |
| **Oracle** | 19c+（已测试 19c / 21c / 26ai） | 模式、表、视图、函数 / 过程 / 包 / 触发器、序列、用户与角色、设计器和备份。可用服务名、SID 或 TNS 别名连接。 |
| **SQLite** | SQLite 3.x；SQLCipher 3–4 | 单个数据库文件，支持 SQLCipher 4 和 SQLCipher 3 加密。没有服务器账户、例程或事件。 |
| **ClickHouse** | 23.9+ | 通过 HTTP 接口访问数据库、表和视图。网格只读；设计器可以编辑字段、默认值和注释。 |
| **Redis** | 2.8+（Streams 5.0+，ACL 6.0+） | 编号数据库、键命名空间、字符串、哈希、列表、集合、有序集合和流。每个键有独立页面，并显示 TTL 和内存。 |
| **MongoDB** | 3.6+ | 数据库、集合和文档。一个文档就是网格的一行，`_id` 是主键，行表单提供 JSON 视图，**表格 / JSON** 切换可以把当前页显示为整页 JSON 文档视图。 |
| **ODBC** | 取决于已安装的 ODBC 驱动 | 任何已安装的 ODBC 驱动。内置 Db2 和 DuckDB 的连接属性、分页、模式限定名和主键处理；表设计器和序列支持达梦 DM8。 |

版本说明：

- **SQL Server** 支持 **2008 R2 及以上版本**（引擎主版本 10.50+）；序列需要 2012+。
  SQL Server 2008 R2 / 2012 默认只提供 TLS 1.0/1.1：未使用 TLS/SSL 时，登录阶段的 TLS 握手失败会
  自动回退为不加密登录（等同于手动选择 加密 → 不加密），无需额外配置即可连接老服务器。2012 之前的
  分页使用 `ROW_NUMBER()`，删除对象和备份恢复使用 `OBJECT_ID` 判断代替 `DROP … IF EXISTS`
  （SQL Server 2016+ 语法），空间字段的结果类型探测会跳过 2012+ 的 DMV。
- **ClickHouse** 23.9 是设计器编辑表注释的最低版本（`ALTER TABLE … MODIFY COMMENT`）。更早的版本仍可
  浏览、查询和导出。
- **Redis** 从 2.8 起使用 RESP2，因此下限是 2.8；Streams 需要 5.0，ACL 需要 6.0。
- **MongoDB** 3.6 是第一个支持 `OP_MSG` 和 sessions 的版本，驱动依赖这两项能力。
- **MySQL** 5.1 / **MariaDB** 10.0 是驱动处理的最老协议版本；更新的 MySQL 8.x/9.x 和 MariaDB 11.x
  都受支持。
- **ODBC（Db2）**：已使用 Db2 11.5.8.0 与 IBM Data Server Driver for ODBC and CLI（Linux x64 +
  unixODBC）测试。分页使用 SQL:2008 的 `OFFSET … FETCH NEXT`（Db2 11.1+ 语法）；11.5.8.0 之前的
  服务端版本未测试。
- **ODBC（DuckDB）**：已使用 DuckDB ODBC 2.0.1.0 驱动测试：可读取存储版本 64–69 的数据库文件，
  实测最低支持 DuckDB v0.9.2，最高验证到 v1.5.6；v0.8.1 及更早版本（存储版本 51）创建的文件
  会被 DuckDB 自身拒绝读取。

通用 ODBC 驱动是没有原生 Rust 驱动时的兜底方案，例如 DB2、达梦、DuckDB 等。它从连接的 `odbc.engine` 读取引擎类型，再套用该引擎的标识符引号、分页和字面量规则。

## 空间字段

- MySQL/MariaDB、PostGIS、SQL Server（`geometry` / `geography`）和 ClickHouse 的几何字段会解码为可读的 WKT（带 SRID），在网格里按 WKT 显示。以文本保存 WKT、EWKT 或十六进制 EWKB 的空间类型字段（包括 SQLite 和 ODBC 结果）也能识别。
- **编辑** 面板的 **图形** 标签用原生画布绘制该值（不需要地图瓦片或内嵌浏览器），自动缩放到画布：支持点、线、带孔多边形、Multi 几何和集合。面板显示几何类型和 SRID，提供 **交换 X/Y** 和 **复制 WKT**；对于坐标明显采用 MySQL/MariaDB 纬度/经度顺序的地理 SRID 会自动交换 X/Y（会显示提示），可用 **交换 X/Y** 切回。
- `.sql` 导出和 `.rgbak` 备份会用引擎自己的空间构造函数（如 `ST_GeomFromText`、`ST_GeomFromEWKT`、`geometry::STGeomFromText`）写入空间值。SQLite BLOB 和 Oracle 对象类型不会解码。

## 连接树差异

- **模式引擎**：SQL Server、PostgreSQL 和 Oracle 显示数据库 → 模式 → 表 / 视图 / 函数 / 查询 / 备份。
- **无模式引擎**：MySQL、MariaDB 和 SQLite 从数据库直接到对象。
- **Redis** 用命名空间文件夹代替 SQL 分类，数据库行本身就是全部键视图；键页面和编辑器见 [Redis](./redis.html)。
- **MongoDB** 把对象叫作 **集合**，并用集合对话框代替 SQL 设计器。

## 由能力驱动的界面

用户、函数、序列、备份和设计器标签只在当前连接的引擎支持时出现（函数等按数据库列出的标签还需要已打开数据库）；无法使用的主标签会从工具栏隐藏，而不是显示为禁用。同一条规则也会隐藏只读网格上的编辑操作：

- ClickHouse 没有唯一行键，更新 / 删除会被拒绝，编辑按钮隐藏；导入仍然可用。
- 查询结果能映射到单张表时可编辑；连接多张表时只读，双击打开只读原地字段，编辑面板也以只读方式打开。
- Redis 键页面有自己的编辑器，不使用 SQL 网格；流和 ReJSON 键是只读的。
- PostgreSQL 数据库的右键菜单提供 **扩展管理...**，可安装、更新、移动、编辑注释和卸载数据库扩展。详见 [扩展](./extensions.html)。

## 连接字段

每个驱动声明自己的连接表单。常规页放标准的主机 / 端口 / 用户 / 密码字段，引擎再补充自己需要的内容：Oracle 的服务名、SID 或 TNS 别名；SQL Server 的验证方式和应用程序名；SQLite 的文件路径和加密模式；Redis 的键列表上限；MongoDB 的认证数据库；ClickHouse 的 HTTP / HTTPS 端口。

连接表单、TLS 和隧道页见 [连接](./connections.html)，各引擎的设计器标签见 [表设计器](./table-designer.html)。
