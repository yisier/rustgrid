# 更新日志

[English](CHANGELOG.md) | 简体中文 | [Русский](CHANGELOG_ru.md)

本文件记录 RustGrid 的每个版本变更。格式参考
[Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循
[语义化版本](https://semver.org/lang/zh-CN/)。

## [0.2.1] - 2027-01-01

### 新增

- 连接：导入连接菜单和连接树上的“粘贴连接 (URL)”支持受支持引擎的 JDBC、R2DBC 和
  `scheme://` 连接 URL
  （[#187](https://github.com/yisier/rustgrid/pull/187)，由 [@balkin](https://github.com/balkin) 提交）。
- 命令行界面：连接和数据库右键菜单可打开终端风格页签，支持执行 SQL、ASCII 表格输出、
  历史记录、SQL 补全与滚动；MyCat 的 `mycat_config` 结果也可正常显示
  （[#173](https://github.com/yisier/rustgrid/issues/173)、
  [#177](https://github.com/yisier/rustgrid/issues/177)、
  [#178](https://github.com/yisier/rustgrid/pull/178)，由 [@tobinSen](https://github.com/tobinSen) 提交）。
- 查询：“打开”“打开本地 SQL”“最近文件”和“保存到本地”（`.sql`）可管理已保存查询和
  本地查询文件
  （[#179](https://github.com/yisier/rustgrid/pull/179)，由 [@mingruankeji](https://github.com/mingruankeji) 提交）。

### 变更

- 查询：选项 → SQL 执行新增“查询结果行数上限”（0 表示不限制），超出时截断结果，并在
  支持的引擎上让服务端限制行数；FROM/JOIN 及逗号分隔多表补全改为优先提供表名和对应字段
  （[#169](https://github.com/yisier/rustgrid/issues/169)）。
- 搜索：连接树、对象列表和选择器忽略 `_`、`-`、`.`、空格等分隔符，输入 `order item`
  也能找到 `order_item`（[#171](https://github.com/yisier/rustgrid/issues/171)）。
- 表设计器：预览、DDL 和触发器编辑器跟随 SQL 编辑器字体；DDL 页签下点击其他表直接切到
  其 DDL，并只加载所需数据
  （[#180](https://github.com/yisier/rustgrid/issues/180)、
  [#181](https://github.com/yisier/rustgrid/pull/181)，由 [@tobinSen](https://github.com/tobinSen) 提交）。
- 表格：筛选/排序面板按钮样式统一，暂无筛选条件或排序规则时隐藏底部栏
  （[#182](https://github.com/yisier/rustgrid/issues/182)、
  [#184](https://github.com/yisier/rustgrid/issues/184)、
  [#185](https://github.com/yisier/rustgrid/pull/185)，由 [@tobinSen](https://github.com/tobinSen) 提交）。
- SQL 编辑器：新增 13.5px 字号选项。
- 文档：更新设置指南和截图，网站切换语言后跳转不再丢失所选语言。

### 修复

- MySQL：认证切换后的 `caching_sha2_password` 完整认证改用新 nonce，空密码及 MariaDB
  风格插件数据包在未勾选 TLS 时也能正常登录
  （[#165](https://github.com/yisier/rustgrid/issues/165)）。
- MySQL：MyCat 连接会折叠 DDL 空白并去掉当前逻辑库前缀，同时对表列表去重，表设计器
  修改可正常执行
  （[#170](https://github.com/yisier/rustgrid/issues/170)、
  [#175](https://github.com/yisier/rustgrid/pull/175)，由 [@tobinSen](https://github.com/tobinSen) 提交）。
- MySQL：MyCat 的字符集/排序规则元数据查询先选择数据库，表设计器选项列表可正常加载
  （[#180](https://github.com/yisier/rustgrid/issues/180)、
  [#181](https://github.com/yisier/rustgrid/pull/181)，由 [@tobinSen](https://github.com/tobinSen) 提交）。
- SQL 编辑器：`APPLY` 仅在支持它的方言中高亮，新建查询和设计器编辑器首帧即使用正确
  方言（[#166](https://github.com/yisier/rustgrid/issues/166)、
  [#167](https://github.com/yisier/rustgrid/pull/167)，由 [@muhlisgursoy](https://github.com/muhlisgursoy) 提交）。
- 构建：修复测试失败和 macOS 下的 clippy 报错
  （[#190](https://github.com/yisier/rustgrid/pull/190)，由 [@balkin](https://github.com/balkin) 提交）。

## [0.1.33] - 2026-12-30

### 变更

- 连接：从 DataGrip 剪贴板粘贴连接移入“导入连接”子菜单。

### 修复

- MySQL：拒绝服务端预处理语句的代理（如 MyCat）回退文本协议并选择数据库，表可正常打开
  （[#160](https://github.com/yisier/rustgrid/issues/160)）。
- MySQL：未勾选 TLS/SSL 时，MySQL 8 的 `caching_sha2_password` 账号通过服务器 RSA 公钥完成认证
  （[#165](https://github.com/yisier/rustgrid/issues/165)）。
- SQL Server：支持 SQL Server 2008 R2 / 2012，旧版 TLS 握手失败时回退为不加密登录，并避免使用
  `DROP ... IF EXISTS`（[#159](https://github.com/yisier/rustgrid/issues/159)）。
- 表格：触控板滚动手势锁定为单一方向
  （[#163](https://github.com/yisier/rustgrid/issues/163)）。
- 表格：表头悬停提示始终显示完整字段名和注释
  （[#156](https://github.com/yisier/rustgrid/issues/156)）。
- 导出：按表格列顺序导出，Excel 中超过 15 位的整数保持精确，Oracle 日期按统一格式输出
  （[#156](https://github.com/yisier/rustgrid/issues/156)）。
- Oracle：`DATE`、`TIMESTAMP` 显示为 `YYYY-MM-DD HH:MM:SS`，`DATE` 选择器包含时间行
  （[#156](https://github.com/yisier/rustgrid/issues/156)）。
- 导入：列类型推断扫描整张工作表（[#155](https://github.com/yisier/rustgrid/issues/155)）。
- 查询：新建查询默认沿用当前查询页的连接、数据库和模式
  （[#161](https://github.com/yisier/rustgrid/issues/161)）。
- 连接树：分类展开状态按模式分别保存。
- 对象页签：关闭当前页签后返回对象页。

## [0.1.32] - 2026-12-29

### 新增

- 表：复制表后可粘贴到任意数据库或连接，跨引擎复制自动映射列类型，目标表已存在时可选择
  自动重命名、跳过或覆盖（[#140](https://github.com/yisier/rustgrid/issues/140)）。
- 只读安全模式：Oracle 和 SQL Server 连接拒绝写入和非只读 SQL，表格与查询结果以只读打开，
  并隐藏设计器和导入入口（[#141](https://github.com/yisier/rustgrid/issues/141)）。
- 表格：Ctrl+Shift+F 打开字段弹窗，单击字段名或按 Enter 跳转到该列；查询结果也有同样的可搜索
  列表（[#141](https://github.com/yisier/rustgrid/issues/141)）。
- 安装：Windows 上提供 Scoop，macOS 和 Linux 上提供 Homebrew
  （[#133](https://github.com/yisier/rustgrid/issues/133)）。

### 变更

- 表格：表头默认显示字段类型和注释。
- 查询：保存、美化SQL 和导出结果移到运行栏右端，去掉多余的一行工具栏。

### 修复

- 导入：超大整数保留为文本，decimal 精度和小数位数按数据自动加宽，修复导入失败
  （[#154](https://github.com/yisier/rustgrid/issues/154)）。
- SQL Server：2012 之前的版本（SQL Server 2008 R2 及更早）分页和数据同步改用 `ROW_NUMBER()`
  （[#149](https://github.com/yisier/rustgrid/issues/149)）。
- SQL 编辑器：双击中文时选中整个短语
  （[#152](https://github.com/yisier/rustgrid/issues/152)）。
- SQL 编辑器：美化 SQL 在各引擎中都保留 `[方括号标识符]` 不变。
- SSH 隧道：连接错误立即显示，并支持旧版服务器的传统 SSH 算法。
- 连接表单：测试连接错误提示文字可选中复制。
- 对象页签：打开查询和设计器页签时保留当前对象列表分类。

## [0.1.31] - 2026-12-27

### 新增

- 导入：新建表按目标引擎自身的类型推断各列类型，映射列表新增「类型」列可逐个选择
  （[#142](https://github.com/yisier/rustgrid/issues/142)）。

### 变更

- 文档：重新设计官网首页和文档页面布局。

### 修复

- 连接树：滚动列表不再弹回选中行，手动滚动会取消待执行的跳转
  （[#147](https://github.com/yisier/rustgrid/issues/147)）。
- 对象列表：详细列表和网格视图只渲染可见的行和列，数千张表的数据库保持流畅
  （[#146](https://github.com/yisier/rustgrid/issues/146)）。
- MySQL：`BIT` 列按数字显示和编辑，筛选和主键比较也按数值处理
  （[#144](https://github.com/yisier/rustgrid/issues/144)）。
- 软件更新：Windows 上安装更新后重启会正常关闭窗口退出，不再弹出崩溃提示
  （[#143](https://github.com/yisier/rustgrid/issues/143)）。
- 导入：选中模式时，新表创建在该模式下，已有表也只在该模式下匹配
  （[#142](https://github.com/yisier/rustgrid/issues/142)）。
- 连接树：伪装为 8.x 但实际连接 8.0 之前版本的代理 MySQL（如 JumpServer Magnus）改用 `SHOW`
  语句读取目录元数据（[#139](https://github.com/yisier/rustgrid/issues/139)）。

## [0.1.30] - 2026-12-26

### 新增

- 对象列表：表和视图的详细列表可配置显示列及顺序，并记住默认排序
  （[#119](https://github.com/yisier/rustgrid/issues/119)）。
- 查询：拖入或命令行传入的 `.sql` 文件在绑定到该文件的查询页签中打开，保存时原地覆盖该文件
  （[#137](https://github.com/yisier/rustgrid/issues/137)）。
- 快捷键：Ctrl+D 设计所选对象，Ctrl+N 新建对象
  （[#135](https://github.com/yisier/rustgrid/issues/135)）。
- 补全：在 `FROM`、`JOIN`、`INTO`、`UPDATE`、`TABLE` 后列出当前数据库的表和视图
  （[#136](https://github.com/yisier/rustgrid/issues/136)）。
- 表格：MongoDB 集合表格新增整页 JSON 文档视图
  （[#124](https://github.com/yisier/rustgrid/issues/124)），并补全各引擎的表行数和数据大小统计。

### 变更

- 补全：表引用后的子句关键字以 `WHERE` 开头，并高亮匹配的输入字符
  （[#120](https://github.com/yisier/rustgrid/issues/120)）。
- MongoDB：集合工具栏按钮改为简短标签（打开、设计、新建、删除）。
- Redis：键列表工具栏统一为与其他对象列表相同的扁平图标加文字样式。
- 菜单：右键菜单标签去掉末尾省略号，网格右键菜单中「设计」移到「刷新」上方。

### 修复

- 连接树：多数据库时侧边栏按视口虚拟化渲染，MySQL 5.7/MariaDB 通过 SHOW 语句读取目录元数据，
  避免逐个模式扫描表文件（[#139](https://github.com/yisier/rustgrid/issues/139)）。
- PostgreSQL：删除数据库前先释放缓存的连接池，删除对话框保持打开并显示删除中状态
  （[#138](https://github.com/yisier/rustgrid/issues/138)）。
- 连接树：点击分类或叶子节点同步切换主功能栏。
- 数据库：移除数据库编辑器的空占位页签，连接后自动刷新用户列表。
- 查询：未连接的查询页签隐藏行号区运行按钮。

## [0.1.29] - 2026-12-24

### 新增

- SQL 编辑器：每条 SQL 语句在行号区显示运行按钮，点击即可运行该语句
  （[#122](https://github.com/yisier/rustgrid/issues/122)）。
- 表设计器：新增只读「DDL」页签，显示表当前的格式化定义并提供复制按钮
  （[#131](https://github.com/yisier/rustgrid/issues/131)）。
- 补全：重做补全列表行，显示简短字段类型和类型图标，弹窗更宽并随内容自适应，可拖动边缘调整
  宽度，悬停提示显示完整文本（[#120](https://github.com/yisier/rustgrid/issues/120)）。

### 变更

- SQL 编辑器：仅在有未保存修改时启用「保存」，保存后显示提示。
- 补全：带限定名的表（`schema.table`）可补全其字段，所有匹配字段排在关键字之前，悬停提示
  显示字段注释（[#120](https://github.com/yisier/rustgrid/issues/120)）。
- 表设计器：简化页签，移除「排除」「规则」「分区」页签，MySQL/MariaDB 的表注释移到「选项」；
  重新设计字段操作图标。

### 修复

- 连接树：单击分类只选中，双击展开或折叠（箭头仍可单击切换），除非开启「单击模式」。
- 连接树：切换主标签时保留已选表的选中高亮，查询和备份标签根据所选表等叶子行推断模式。

## [0.1.28] - 2026-12-23

### 新增

- 选项：设置页重新划分为「常规」「外观」「编辑」「表格」「SQL 执行」「快捷键」和「关于」，
  每页都有独立的「恢复默认」，底部提供「全部恢复默认」。
- 工具栏：引擎不支持或尚不可用的主标签直接隐藏而不再置灰，表操作换用新的「打开」「设计」
  「新建」「删除」图标。
- MongoDB：查询页签除 JSON 命令外支持 shell 风格查询（`find`、`findOne`、`aggregate`、
  `countDocuments`、`distinct` 等），表格状态栏显示等价的 shell 查询（含筛选、排序和分页）
  （[#125](https://github.com/yisier/rustgrid/issues/125)）。

### 修复

- SQLite：旧数据库的 GBK/GB18030 文本正常解码而不再显示为 NULL，编辑器统一 CRLF 和 CR
  换行符避免长文本重叠，添加列后网格不再崩溃
  （[#128](https://github.com/yisier/rustgrid/issues/128)）。
- 对象信息：切换表页签时同步更新右侧对象信息，不再停留在上一张表
  （[#123](https://github.com/yisier/rustgrid/issues/123)）。
- 查询：新建查询时模式保持为空，使用引擎的默认模式（如 PostgreSQL 的 `public`），不再预选
  第一个模式（[#121](https://github.com/yisier/rustgrid/issues/121)）。

## [0.1.27] - 2026-12-22

### 新增

- SQL 编辑器：在子句关键字后输入空格会弹出字段列表，补全支持多词子句（`ORDER BY`、`LEFT JOIN`
  等）和各引擎关键字（[#120](https://github.com/yisier/rustgrid/issues/120)）。
- 表设计器：拖动表头边缘可调整字段列表和各子页签表格的列宽
  （[#117](https://github.com/yisier/rustgrid/issues/117)）。
- 表格与对象：字段筛选增加「跳转到列」，列头增加「复制列名」，对象右键菜单和 Ctrl+C
  可复制所选名称（[#112](https://github.com/yisier/rustgrid/issues/112)）。
- 对象信息：新增刷新和关闭按钮，DDL 页签改为文字标签，连接和数据库右键菜单新增「对象信息」。
- ODBC：支持 IBM Db2 和 DuckDB，包括连接参数、分页、带模式的表名和主键。

### 修复

- 对象信息：执行查询、修改结构及刷新表后自动更新详情和 DDL
  （[#115](https://github.com/yisier/rustgrid/issues/115)）。
- 表：重命名显示进度，复制时提示新表名（多选粘贴先确认），多选可批量打开、复制、导出、转储和删除；
  MySQL 表列表改用目录行数估算，不再因逐表统计导致重命名和删除卡住
  （[#116](https://github.com/yisier/rustgrid/issues/116)）。
- 选项：字体下拉框列出已安装字体，已保存但未安装的字体会标注（未安装）
  （[#118](https://github.com/yisier/rustgrid/issues/118)）。

## [0.1.26] - 2026-12-19

### 新增

- 序列：连接树新增「序列」，可在属性页和 DDL 页查看并修改序列（PostgreSQL、Oracle、SQL Server、
  MariaDB、达梦）。
- 表设计器：字段列表新增可编辑的「默认」列，可在 选项 → 表格 中用「展示默认值」开关控制
  （[#109](https://github.com/yisier/rustgrid/issues/109)）。
- 表设计器：SQL Server 标识列支持设置标识种子、增量和当前标识值，已有列也可设为自增（保存时
  重建表），字段列表新增「自增」勾选列。
- 表：右键菜单新增「编写脚本为」，可在新查询页生成 SELECT、INSERT、UPDATE 或 DELETE 语句
  （视图仅 SELECT）。
- 表：右键菜单或 Ctrl+C / Ctrl+V 可复制表（结构和数据 / 仅结构），按 Delete 删除所选表。
- 连接：支持从 `.idea/dataSources.xml` 导入或粘贴 DataGrip / IntelliJ IDEA 连接
  （[#107](https://github.com/yisier/rustgrid/issues/107)）。
- ODBC：达梦 DM8 连接支持浏览和表设计器。

### 变更

- 启动：加快冷启动速度。
- 表设计器：SQL Server 字段列表不再显示「比例」「计算列」「稀疏」列。

### 修复

- MySQL：新连接不再默认设置查询超时，旧配置中的 30 秒默认值也会移除，大表分页和备份不再被中断
  （[#113](https://github.com/yisier/rustgrid/issues/113)）。
- 表格：复制为 INSERT 时使用引擎自身的标识符引号。

## [0.1.25] - 2026-12-16

### 新增

- 表格：可调整高度的底部「编辑」面板（F2）可编辑超长文本
  （[#80](https://github.com/yisier/rustgrid/issues/80)）、JSON、十六进制和图像；保存（Ctrl+S）应用并提交修改，
  关闭（Esc）放弃修改。查询结果也可打开同一面板。
- PostgreSQL：数据库右键菜单新增「扩展管理」，可查看、安装、更新、更改模式、编辑注释和删除扩展
  （[#101](https://github.com/yisier/rustgrid/issues/101)）。
- 空间字段：几何列显示为 WKT，可在编辑面板的「图形」标签中原生预览（含 SRID 与 交换 X/Y）；SQL 导出和备份
  使用引擎的空间构造函数，非 ASCII 文本也不再导致解析崩溃
  （[#100](https://github.com/yisier/rustgrid/issues/100)）。
- 连接：测试连接可中途停止，连接名留空时自动生成。
- 主窗口记住大小、位置和最大化状态（随「启动时恢复」）
  （[#103](https://github.com/yisier/rustgrid/issues/103)）。

### 变更

- 表设计器：子标签改为工具栏上方的分段标签栏。
- 对象工具栏：表操作名称缩短为 打开、设计、新建、删除。
- 悬停提示和右键菜单显示各命令的快捷键。

### 修复

- MySQL：没有可用 `INFORMATION_SCHEMA` 的服务器也能列出表、显示数据并设计表
  （[#91](https://github.com/yisier/rustgrid/issues/91)）。
- MySQL：筛选值改用标准 SQL 字面量，Doris 等服务器可正常识别
  （[#104](https://github.com/yisier/rustgrid/issues/104)）。
- 连接树：搜索时可折叠分支（[#102](https://github.com/yisier/rustgrid/issues/102)）。

## [0.1.24] - 2026-12-13

### 新增

- 表格：在当前页查找与替换，支持区分大小写、全字匹配和全部替换
  （[#92](https://github.com/yisier/rustgrid/issues/92)）。
- 补全：表名后显示表的注释，不再显示库名
  （[#95](https://github.com/yisier/rustgrid/issues/95)）。
- macOS：新增原生应用菜单（关于、选项、退出）
  （[#99](https://github.com/yisier/rustgrid/issues/99)）。
- macOS：⌘Q 退出应用，⌘W 关闭标签页或前台窗口
  （[#98](https://github.com/yisier/rustgrid/issues/98)）。

### 变更

- 同步：改为「开始比较」按需比较，四张表并行进行、结构比对不再读取 DDL，列表和检查器显示进度
  （[#96](https://github.com/yisier/rustgrid/issues/96)）。
- 菜单与下拉框在窗口边缘可以超出窗口显示。

### 修复

- 主题：深色模式正文颜色调淡，不再刺眼
  （[#97](https://github.com/yisier/rustgrid/issues/97)）。

## [0.1.23] - 2026-12-11

### 新增

- 连接树：右键数据库可设置本地备注，在库名后淡色显示并支持搜索
  （[#79](https://github.com/yisier/rustgrid/issues/79)）。
- 表设计器：timestamp、datetime 列支持「根据当前时间戳更新」
  （[#89](https://github.com/yisier/rustgrid/issues/89)），MySQL 和 Oracle 的字符串字段会填入默认
  长度（[#84](https://github.com/yisier/rustgrid/issues/84)）。
- MongoDB：支持 3.6 及以上服务端（含 4.2）
  （[#87](https://github.com/yisier/rustgrid/issues/87)），无认证连接时用户名可选
  （[#88](https://github.com/yisier/rustgrid/issues/88)）。
- 编辑表单：新增关闭按钮和密码显示切换，多行编辑框高度按字段记住。
- 选项：「常规」页新增主题选择（[#82](https://github.com/yisier/rustgrid/issues/82)）。
- 关于：新增 GitHub 仓库链接。

### 变更

- 编辑表单：切换行和滚动时复用字段编辑器，不再逐行重建，输入更流畅。

### 修复

- 表格：日期选择器识别 datetime2、datetimeoffset、smalldatetime 和 timestamp 列。
- 表格：MySQL 未排序的分页按主键排序，保存记录后行不再错位。
- 表格：字段筛选的「全选 / 反选」只作用于搜索结果。
- 查询：语句中含逗号时单表结果仍可编辑。
- 标签页：设计表打开时双击表格能正常切换
  （[#83](https://github.com/yisier/rustgrid/issues/83)）。
- 文件对话框：无标准扩展名的文件可通过「所有文件」选择
  （[#86](https://github.com/yisier/rustgrid/issues/86)）。
- MongoDB：匿名连接需要认证的服务器时，连接阶段即给出提示并已本地化。

## [0.1.22] - 2026-12-09

### 新增

- 连接：新建/编辑连接窗口新增「数据库」页，可限定连接树显示哪些数据库，支持库名搜索、
  全选 / 清空，以及为受限账号手动添加库名
  （[#78](https://github.com/yisier/rustgrid/issues/78)）。
- 同步：新增「生成迁移 SQL」，按当前模式（仅结构 / 仅数据 / 全部）预览本次同步会为所有比对表
  执行的脚本，可复制与导出。
- 语言：新增繁体中文、日语和韩语，首次启动会按系统语言自动选择。

### 修复

- 同步：「同步」按钮只统计已勾选的表，生成的脚本占满预览面板。
- 连接：数据库列表加载失败时连接树仍显示失败，不再把自定义库名当作真实数据库列出。
- 表格：点击列标题时网格获得焦点。

## [0.1.21] - 2026-12-02

### 修复

- 连接：打开「使用 SSH/HTTP/SOCKS 隧道」后，隧道页立即显示其输入项
  （[#76](https://github.com/yisier/rustgrid/issues/76)）。
- 软件更新：切换「更新源」后立即用新源检查，取消则回到已保存源的结果。

## [0.1.20] - 2026-11-30

### 新增

- 选项：新增「数据」页，可把连接、查询、备份和会话数据迁移到其他目录（先复制文件再切换）。
- 连接树：搜索栏新增「定位到活动标签位置」和「全部折叠」按钮，折叠后已打开的数据库仍保持加载。

### 变更

- 工具栏：「新建连接」按钮改用插头图标。

### 修复

- Linux：窗口边框恢复圆角，各窗口自身的背景也随圆角裁切
  （[#75](https://github.com/yisier/rustgrid/issues/75)）。
- Oracle：驱动不支持的 TNS 别名会在连接前自行解析（[#65](https://github.com/yisier/rustgrid/issues/65)）。

## [0.1.19] - 2026-11-28

### 新增

- 表格：保存或删除记录时显示加载遮罩。
- 表：清空、截断、删除表时显示加载遮罩。
- 表设计器：保存表结构时显示加载遮罩。

### 变更

- 软件更新：选项 → 关于 改为与选项一致的布局，新增「更新源」（GitHub / CNB）；检查与安装改用
  发布清单并校验 SHA-256，避开 GitHub 请求频率限制
  （[#61](https://github.com/yisier/rustgrid/issues/61)）；0.1.19 之前的版本需手动更新。

### 修复

- 选项：设置无改动时「应用」不可点击。
- 用户：编辑窗口的长标签自动换行，角色勾选列加宽，SQL 预览不再裁掉第一行
  （[#74](https://github.com/yisier/rustgrid/issues/74)）。
- 连接：新建/编辑窗口增加最小尺寸，长字段提示自动换行。
- 备份：目标行换行，长转储范围名称截断。

## [0.1.18] - 2026-11-27

### 新增

- SQL 编辑器：为 SQL Server 关键字（`DBCC`、`MERGE`、`GO`、`TRY`/`CATCH` 等）和数据类型着色。

### 修复

- PostgreSQL：重新支持 10 之前的服务器（9.3 起），可正常浏览和设计表，自增列以 `serial` 序列创建
  （[#73](https://github.com/yisier/rustgrid/issues/73)）。
- PostgreSQL：查询在编辑器或「运行 SQL 文件」中选择的模式下执行，未限定的表名可以解析。
- 查询：关键字列表未识别的语句也会显示结果集（`DBCC`、MySQL `OPTIMIZE`、SQLite `RETURNING` 等），
  `SET`/`DECLARE` 不再打开空结果标签。
- Linux：所有窗口都上报应用 ID，桌面会把窗口归入 RustGrid 并显示其图标。

## [0.1.17] - 2026-11-26

### 新增

- 表设计器：新增「撤销」（位于「保存」旁，Ctrl+Z 或 Esc 也可），每次改动回退一步。
- 表设计器：「复制」在字段工具栏中复制选中字段，「列名」表头新增字段搜索框（Ctrl+F）。
- 表设计器：在选区内输入或粘贴会填充所有选中单元格，改动过的字段在保存前显示为编辑底色。
- 备份：新建备份、还原、提取和转储的对象列表均可搜索，「全选 / 取消全选」作用于搜索结果。
- 文档：网站指南按模块重新组织，并补充中英文截图。

### 变更

- 界面组件库升级到 gpui-kit 0.11，并采用其菜单、步骤条和可调整分栏。
- 右键菜单和标签菜单支持子菜单与勾选行，Esc 或点击别处关闭。
- 主窗格、查询编辑/结果分栏和用户窗口的权限分栏可通过拖动分隔线调整大小。
- 导入和导出向导的步骤改为紧凑的步骤条，标题更短。
- 表设计器：字段工具栏按钮改为短标签，Ctrl+C / Ctrl+V 只复制和粘贴单元格文本。

### 修复

- 表设计器：离开「类型」单元格时保留输入的类型，切换语言后搜索框占位文字随之更新，点击工具栏后键盘仍停留在表格。
- 连接树：在列表中选择表、视图、函数、查询或备份时，连接树同步高亮同一行，不再出现两行同时选中。
- 同步：表筛选现在同时限制实际同步的对象和「同步」按钮的计数。
- 备份：对象搜索框移到「已选」旁，窄窗口中计数仍可完整显示。
- 备份：列表去掉容易误解的「注释」列，详情的同名字段改称「配置名称」
  （[#71](https://github.com/yisier/rustgrid/issues/71)）。

## [0.1.16] - 2026-11-22

### 新增

- 备份：「转储 SQL 文件」打开「对象选择 / 信息日志」窗口，可针对数据库、模式或单张表选择要转储的对象。
- 表设计器：可在「枚举值」编辑器中编辑 `ENUM` 和 `SET` 的成员值，并将其作为默认值建议
  （[#67](https://github.com/yisier/rustgrid/issues/67)）。
- 表设计器：类型单元格可直接输入类型，如 `varchar(50)`、`int unsigned`。
- 查询：连接树的模式节点也提供「运行 SQL 文件」，并在该模式中执行
  （[#70](https://github.com/yisier/rustgrid/issues/70)）。
- 文档网站：新增中英文使用指南和性能报告。

### 变更

- 备份：转储、提取和还原脚本先写入删除语句再创建对象，按外键先后排列表，并在导入数据时关闭外键检查。
- 备份：提取的 SQL 使用源引擎的标识符引用方式。
- 表格：粘贴单个值时填充所有选中的单元格。
- 备份：日志可整体选中，Ctrl+C 可跨行复制。
- 查询：运行较长的 SQL 文件时窗口保持响应，执行结束后自动刷新连接的对象。
- 选项：窗口只显示选项名称和控件，每项的说明移至网站「设置」页面。

### 修复

- 备份：新建时使用连接树中选中的模式。
- 表设计器：不再为 `ENUM`/`SET` 字段显示长度和小数位。

## [0.1.15] - 2026-11-18

### 新增

- 支持 ClickHouse：通过 HTTP 连接，浏览数据库、表和视图，执行 SQL 并设计表。
- 表格在离开一行时保存，在最后一行按向下键新建记录并显示列默认值，`ENUM` 单元格可从下拉框选择
  （[#66](https://github.com/yisier/rustgrid/pull/66)）。
- 表设计器支持键盘操作：方向键、Tab、Home/End、Insert、Ctrl+Delete 和 F6 在字段与详情之间移动。
- 标签页可拖动排序，带浮动的标签预览和落点标记，标签菜单新增「关闭右侧」
  （[#64](https://github.com/yisier/rustgrid/issues/64)）。
- 表的右键菜单新增「对象信息」和「转储 SQL 文件」。

### 变更

- 「排序」面板改为与筛选器一致的外观，拖动规则所在行即可调整顺序。
- 连接表单按引擎声明自身字段的位置；Oracle 的连接类型、TNS 别名和描述符为单选与多行字段。

### 修复

- OceanBase 3.x 可以连接，并可打开表设计器、函数和视图
  （[#62](https://github.com/yisier/rustgrid/issues/62)）。
- MySQL 脚本会执行条件注释中的语句。
- 只读表格显示「刷新」和「只读」，不再显示一排不可用的记录按钮。
- 冻结列后水平滚动条仍可拖动，只读单元格的文本可选中复制。
- 连续点击保存不会重复插入同一新行，隐藏或重排字段后新行默认值仍属于原字段。
- 编辑数据库时数据库名称可选中复制。
- 调整面板宽度后标签栏宽度保持正确，拖动标签页不再导致崩溃。

## [0.1.14] - 2026-11-13

### 新增

- 「选项」新增导航面板、主面板和表格字体与 Ctrl + 鼠标滚轮缩放，新增「应用」按钮并重做布局
  （[#58](https://github.com/yisier/rustgrid/issues/58)）。

### 变更

- 大结果集解码大幅提速，百万行数据的查询只需此前一小部分时间
  （[#58](https://github.com/yisier/rustgrid/issues/58)）。

## [0.1.13] - 2026-11-12

### 新增

- 「分组查询」在分组的每个连接上执行同一段 SQL，每个连接一个结果页，并可保存。
- 连接树搜索支持分组、嵌套分组路径和「分组.连接」。
- SQL 补全增加 SQL Server 与 SQLite 内置函数。

### 修复

- 通过 UDAL/TeleDB DBProxy 连接可以列出表、显示数据库信息并打开表设计器
  （[#56](https://github.com/yisier/rustgrid/issues/56)）。
- 通过代理执行的查询不再报 `buffer exhausted`
  （[#56](https://github.com/yisier/rustgrid/issues/56)）。

## [0.1.12] - 2026-11-11

### 新增

- 「限制记录」增加每页 100 条的分页大小。

### 变更

- 表格加载时显示居中的加载卡片。
- 表格先显示数据行再统计总数，统计完成前状态栏会说明正在统计。

### 修复

- 对大表筛选不再需要几十秒（[#57](https://github.com/yisier/rustgrid/issues/57)）。
- 筛选结果较少时直接由当前页得出总数，不再重复扫描整表。
- 空表显示空状态，Insert 和 F5 在空表中也可用（[#51](https://github.com/yisier/rustgrid/issues/51)）。
- 表格列比窗口宽时，空状态保持居中。
- 通过 UDAL/TeleDB 的 DBProxy 打开数据库不再报「No database selected」（[#56](https://github.com/yisier/rustgrid/issues/56)）。

## [0.1.11] - 2026-11-10

### 新增

- SQLite 连接设置中增加支持 SQLCipher 3/4 加密数据库（[#53](https://github.com/yisier/rustgrid/issues/53)）。
- 表设计器可粘贴字段，连同完整定义复制到其他表（[#54](https://github.com/yisier/rustgrid/pull/54)）。
- 表格记录操作按钮带提示和快捷键，Insert 可新增一行（[#51](https://github.com/yisier/rustgrid/issues/51)）。

### 修复

- macOS 程序坞图标不再偏大（[#49](https://github.com/yisier/rustgrid/issues/49)）。
- 筛选或排序后表格滚动条不再闪烁（[#50](https://github.com/yisier/rustgrid/issues/50)）。
- 字段筛选的按钮在长语言下保持在弹窗内（[#52](https://github.com/yisier/rustgrid/issues/52)）。
- 连接树搜索只包含已打开的模式，点击模式的展开箭头会打开它（[#44](https://github.com/yisier/rustgrid/issues/44)）。
- 保存单元格后，翻页加载期间新值保持显示。
- 连接树中正在加载的行显示加载动画。

## [0.1.10] - 2026-11-09

### 新增

- ODBC 连接可查看对象 DDL、转储/备份与还原表、通过导入向导建表，并为 SQL Server、PostgreSQL、SQLite 和 Oracle 设计视图。

### 变更

- 左侧导航栏开关移到状态栏最左端。
- 选中单元格区域后滚轮滚动表格；拖动选区超出边缘时自动滚动。

### 修复

- ODBC 登录不再长时间无响应，操作也不会相互干扰。
- ODBC 连接 MySQL 时，中文等非拉丁文字不再变成 `?`，筛选、排序、分页和按主键编辑均正常。
- SQLite 表在对象列表中显示数据长度和下一个自增值。
- SQL Server 脚本把 `GO` 与 `GO n` 当作客户端批处理分隔符。
- 连接树搜索不再搜到从未打开的模式中的表（[#44](https://github.com/yisier/rustgrid/issues/44)）。

## [0.1.9] - 2026-11-08

### 新增

- 支持 MongoDB：以表格浏览集合、按整条 JSON 文档编辑一行、筛选排序、运行 JSON 命令、复制行为插入命令，并可新建/设计集合（新建数据库时一并创建第一个集合）。
- 表格、表单和 JSON 视图中的 JSON 值使用 VS Code 配色。
- 「限制记录」改用下拉框选择每页记录数（500–10000）。

### 变更

- 状态栏始终完整显示 SQL 语句，可用滚轮平移；选中统计移到记录工具栏。
- 删除数据库改用与其他对象相同的确认对话框。
- 下载包和安装后的体积更小。

### 修复

- 在筛选值中按回车会导致程序退出（[#40](https://github.com/yisier/rustgrid/issues/40)）。
- SQL Server 可连接仅支持 TLS 1.0/1.1 的服务器，新增「不加密(不安全)」选项（[#31](https://github.com/yisier/rustgrid/issues/31)）。
- MySQL 可通过拒绝服务端预处理语句的代理（UDAL/TeleDB DBProxy）正常使用（[#42](https://github.com/yisier/rustgrid/issues/42)）。
- 导入集合自身导出的数据时更新匹配文档，不再报主键重复。
- 集合对话框显示「取消」和「创建」按钮。
- 页码框按 Esc 不再导致程序退出。
- 删除表、视图或函数后选中其所在的行。
- 右键点击连接树中的表格时保持其选中状态（[#43](https://github.com/yisier/rustgrid/issues/43)）。
- 表单可以滚动。
- 无法读取函数或事件时，备份窗口仍列出表和视图。

## [0.1.8] - 2026-11-05

### 新增

- 拖动表格选择区的填充柄可延续数字、日期序列或重复内容。
- 右键单元格选「筛选」可按该值筛选表格。
- 每个列表页都提供「刷新」，也可按 F5；同步配置列表同样可刷新。
- Ctrl+F 可聚焦连接树、对象列表、用户、备份和已保存查询的搜索框。
- 表单中的长文本和 JSON 使用多行编辑器，JSON 以代码块显示并带「格式化」开关。
- 复制表或视图的 DDL 后显示「已复制」。

### 修复

- 连接失败后回到未连接状态，不再保持红色；连接中显示加载动画。
- 空表格显示紧凑的「暂无数据」卡片。
- 删除筛选条件后立即生效，筛选面板新增「清空」。
- SQL Server 的表 DDL 和注释、SQLite 的表/视图 DDL、Oracle 的虚拟列现在都能正确读取。
- 从连接树打开已打开的表不再崩溃。
- 表单打开时，编辑表单按钮保持高亮。
- 同步窗口的「模式」选择框不再等到两侧都选好才可用。

## [0.1.7] - 2026-11-04

### 新增

- 右键点击列标题可「筛选」「冻结列」/「取消冻结」/「取消冻结全部列」「隐藏列」和「刷新」。
- 冻结列固定在最左侧，标题和「字段筛选」列表带锁标记。
- 日期、时间筛选值可打开日历和时间选择器。
- 把 SQLite 数据库文件拖到窗口上即可打开为连接，再次拖入同一文件复用已有连接。
- 崩溃信息写入配置目录下的 `crash.log`。

### 变更

- 同步窗口更紧凑，「隐藏对比一致的项」显示隐藏的表数。
- 查询编辑器右键菜单不再列出「运行」和「重做」。

### 修复

- macOS 上的打开文件对话框不再把 `.db`、`.sqlite`、`.sql`、`.rgc`、`.ncx` 等文件置灰。

## [0.1.6] - 2026-11-03

### 新增

- 连接树支持搜索：名称片段、「模式.表」「数据库.模式.表」。
- 表单编辑模式：选择表格内行数据，切换表单视图。
- 支持复制行（Ctrl+D），自增列和生成列自动留空。

### 变更

- 打开表数据页自动选中第一行。

## [0.1.5] - 2026-11-02

### 新增

- Redis 键列表新增「分组」列（键名首个冒号之前的部分），默认按分组排序。
- 查询编辑器为 Redis 的命令和键提供语法着色与补全。
- 右键点击连接树中的 Redis 命名空间可「新建键」或「刷新」。
- 键页面的 JSON 视图带语法着色。

### 变更

- Redis 数据库菜单以「新建键」替代「运行 SQL 文件」和「转储 SQL 文件」，Redis 查询标签页隐藏「美化SQL」。
- 「新建键」会带出所选命名空间的前缀。
- 翻页、排序和筛选保持表格的横向滚动位置，排序同时保持列宽。
- 连接树的滚动条只在滚动时出现，并不再压住分隔线。
- 不显示行号的编辑器不再预留空白折叠栏。

### 修复

- 点击连接树中的 Redis 命名空间不再导致程序退出。
- 保存字符串键时读取编辑器的当前内容，并提示「已保存」。
- 只高亮当前的 Redis 命名空间，之前筛选过的命名空间不会再保持选中。

## [0.1.4] - 2026-11-01

### 新增

- 新增 Redis 连接。
- 结构同步可为 SQL Server 与 PostgreSQL 选择源和目标模式。

### 变更

- 平铺网格的对象列表可用鼠标滚轮横向滚动。
- 分页输入框支持输入、粘贴和输入法，上下键按 100 调整记录数。
- 导入遇到失败行会继续，「备份」在连接树中可展开到文件。
- 关于页的更新日志、同步日志和错误对话框中的文字可以选择并复制。

### 修复

- 右键点击树中的已保存查询或备份项不再导致程序退出。
- 关闭数据库时会一并关闭其标签页，对象列表跟随连接树的选择。
- 单元格失焦后自动保存会提示成功。
- 筛选面板与连接树始终与当前视图一致。
- Ctrl+点击把单元格移出「全选」后，其余选区仍然正确。
- 平铺网格中较长的备份名称可以完整显示。

## [0.1.3] - 2026-10-28

### 新增

- MySQL 连接新增可选的「兼容模式 → StarRocks」，可正常浏览、分页与编辑，启用时隐藏其不支持的用户、
  函数、表设计器与备份/还原。
- 查询工具栏新增「导出结果」，可导出单个或多个结果集；多个结果会写进同一个 `.xlsx` 工作簿的
  不同工作表。
- 导出表格数据时可选择全部记录或当前页筛选、排序后的行。

### 变更

- 关闭「启动时恢复」后，启动时连接、数据库和分组默认折叠。
- 备份对话框中，只有名称或所选对象发生变化后「保存」才可用。

### 修复

- 筛选面板与已应用的 WHERE 条件保持同步，所选列就是实际用于筛选的列。
- MySQL 的 TIMESTAMP 列显示服务器时间，不再显示原始字节。

## [0.1.2] - 2026-10-26

### 新增

- 表设计器的字段列表像数据表格一样选择：拖动或 Shift 扩展范围、Ctrl 切换单元格、Ctrl+A 全选、
  点击行首选中整行，Ctrl+C 复制选区。

### 变更

- 数据表格右键菜单不再提供「插入行」。
- 表设计器的删除、上移、下移作用于选中的所有字段行。

### 修复

- 在表设计器中调整字段顺序后可以正常保存，不再提示「暂无更改」。
- 点击主标签会清空该列表的搜索，重新显示全部对象；「保留对象搜索」现在只覆盖数据库与连接切换。
- 备份：删除、还原、提取作用于当前数据库中所选的那一行，不会再误用其他数据库中的同名文件。
- 备份：长时间运行时，已用时间会持续更新。
- 备份：运行结束后选中刚写入的文件，粘贴文件后列表选中项也会同步。
- 粘贴复制的记录会保留 NULL 值，数字列不再因空字符串而保存失败。
- 保存表格修改后会提示成功，保存 / Ctrl+S 在没有修改时会提示无需保存。
- 刷新表格后会提示刷新完成。
- 从数据表格右键菜单删除记录不再导致程序闪退。

## [0.1.1] - 2026-10-22

### 新增

- 新增俄语界面及其更新日志（[#22](https://github.com/yisier/rustgrid/pull/22)）。
- 选项 → 常规：新增「单击模式」，连接、数据库、表等对象单击即可打开
  （[#14](https://github.com/yisier/rustgrid/issues/14)）。
- 选项 → 关于 按界面语言显示新版本的更新日志。

### 变更

- 所有窗口统一使用同一套标题栏，窗口按钮交给系统绘制
  （[#21](https://github.com/yisier/rustgrid/issues/21)）。

### 修复

- MySQL 5.7 等没有 `GENERATION_EXPRESSION` 的服务器：表设计器与结构同步不再报 1054 错误
  （[#20](https://github.com/yisier/rustgrid/issues/20)）。
- 点击 表 / 视图 分类时，对象列表不再跳动或重新布局
  （[#23](https://github.com/yisier/rustgrid/issues/23)）。
- 俄语等较长的标签不再挤掉同步页的运行按钮。
- 中文连接树的分类名称不再回退成英文。
- 关闭有未保存改动的窗口时总会确认，包括 Alt+F4。

## [0.1.0] - 2026-10-21

### 新增

- 新增「同步」主标签（位于「备份」之后）：把源库与目标库做比对（支持跨引擎），按仅结构、仅数据、
  结构与数据、全量同步四种模式应用差异，带逐表状态、行级差异、SQL 预览、运行日志与可保存的配置。
- 表设计器新增 PostgreSQL 的排除约束与重写规则、触发器、MySQL/MariaDB 分区，并可编辑
  PostgreSQL 标识列（生成方式、起始值、增量）。
- 表设计器按所选列的类型提示常用默认值，字段网格像数据表格一样移动（方向键、Tab、Enter/F2）。
- 对象列表可一次清空或截断选中的多张表。

### 修复

- PostgreSQL：查询结果重新显示结果集（[#12](https://github.com/yisier/rustgrid/issues/12)），表设计器
  可以正常完成（[#15](https://github.com/yisier/rustgrid/issues/15)）。
- PostgreSQL：ORDER BY 保留列的原生类型，数字与日期不再按文本排序。
- 切换界面语言后，搜索与筛选框的提示文字随之更新
  （[#19](https://github.com/yisier/rustgrid/issues/19)）。
- 加载分页时表格不再上下跳动。
- 从鼠标位置打开的菜单出现在指针下方，连接树的分组重命名输入框恢复可输入，切换主题后对象列表
  立即重绘。
- 选项窗口与同步选项弹窗中的长标签自动换行。

## [0.0.15] - 2026-10-19

### 新增

- 详细列表支持排序：点击列标题按该列排序，再点一次反向，覆盖 表、视图、函数、用户、备份 与 查询 列表。
- 选项 → 编辑器：新增「Ctrl + 鼠标滚轮调整字体大小」，默认打开，按住 Ctrl 在查询编辑器上滚动即可缩放字体。
- 选项 → 常规：新增「启动时恢复」，默认打开，下次启动恢复上次的查询标签、连接、打开的数据库与表格标签。
- 查询结果标签放不下时，两端出现 ← / → 翻页按钮。

### 变更

- 详细列表更紧凑（行高 28px），同一区域能显示更多行。
- 选项 → 常规：对象搜索开关改为「保留对象搜索」，默认打开，且各列表（表、视图、函数、查询）
  各自保留自己的搜索内容，表的搜索不再影响视图或查询。
- 选项 → 编辑器 的字体、字号、显示行号、自动换行立即作用于已经打开的编辑器，不必再新开查询标签。
- 传输窗口不再自动选择目标连接，当前模式有明确的选中样式，源/目标选择框有足够宽度不再被遮挡。

## [0.0.14] - 2026-10-18

### 新增

- 选项 → 快捷键：所有快捷键都成为可重绑的命令——搜索命令、点输入框按下新组合键、↺ 恢复默认、
  ✕ 移除快捷键，冲突会在两行上标出。
- 连接树与对象列表支持键盘操作：方向键、Page Up / Page Down、Home / End、← / → 折叠展开、
  Enter、F2，输入名称即可跳转。
- 标签页：Ctrl+Q 新建查询、Ctrl+W 关闭、Ctrl+Tab / Ctrl+Shift+Tab 按标签栏顺序切换；
  标签右键菜单显示每项的快捷键。
- 数据表格像电子表格一样移动（方向键、Page Up / Page Down、Home / End、Ctrl+Home / Ctrl+End、
  Tab、Shift 扩展选区），F5 原地刷新，F2 在表格下方打开值编辑器。
- 查询编辑器：Ctrl+K / Ctrl+/ 切换行注释、Ctrl+D 复制行、Ctrl+T 交换行、Alt+↑ / Alt+↓ 移动行，
  美化SQL 可撤销。
- 查询逐条在同一个连接上执行：每条都有自己的结果、错误与耗时，信息 页按语句记录并标出出错的那条。
- 含 `DELIMITER` 与 `CREATE PROCEDURE` 的 MySQL 转储能像 mysql 客户端那样运行。
- 下次启动恢复查询标签（含未保存文本）、连接、打开的数据库与表格标签。
- 选项 → 常规：每次运行的语句上限、遇错停止、切换标签时保留对象搜索；右键设置可复制名称或路径。

### 变更

- 注释对齐 Navicat：`--`、`//`、`#`（MySQL）与未闭合的 `/*` 无论后面有没有空格都注释到行尾，
  看起来被注释掉的内容绝不发给服务器。
- 补全在需要列的位置优先给出语句自身的列与别名。
- 点击已选中的单元格即进入编辑；单元格内的 ← / → 不再跨格。
- 关闭其他选项卡 与 全部关闭 绑定 Ctrl+Alt+W 与 Ctrl+Shift+W，和所有命令一样可重绑。

### 修复

- `DELIMITER GO` 不再在 `CATEGORY` 这类词中间断句。
- `END$$` 能正确结束语句，分隔符前不加空格的例程也能切分。

## [0.0.13] - 2026-10-16

### 新增

- 设计表界面按引擎区分：SQL Server 有自己的 排序规则 / 稀疏、大小 / 比例 / 计算列 与 唯一键 / 检查 页；
  SQLite、PostgreSQL、Oracle 去掉各自没有的页。
- SQL Server 设计器还能编辑唯一约束与检查约束。
- 索引的 字段 编辑器改成 Navicat 的字段列表：勾选字段、拖动排序、设置 排序 / 子部分。
- 设计器的字段表格支持 Tab / Shift+Tab 导航，类型 下拉框可用键盘操作。
- SQL 预览 可选中复制（设计器、用户窗口、对象权限 窗口）。

### 变更

- 索引列自带选项（`DESC`、MySQL 的子部分）并能完整往返。
- 字段 / 被引用的字段 单元格改为下拉：点整格即可，没有「…」按钮。
- 设计器的字段详情、字段列表与 选项 页不再按 MySQL 写死。
- 浅色配色向 Navicat 靠拢：白色界面与清晰分隔线，不再靠大片浅灰。
- 索引 页只列二级索引；主键改由 字段 页管理。
- 第一个字段前面的行头列变窄，设计器的标签统一到同一条左边缘。
- 索引类型 显示引擎自己的类型文本；索引方法 仅在引擎有多种类型时出现。
- 设计器的 触发器 标签页已移除（它只会是一张空表）。

### 修复

- 设计器的表格可以用鼠标滚轮滚动。
- 自动递增只在该引擎允许的类型上出现，不再显示点了没用的控件。
- 保存表结构会提示成功并退出正在编辑的单元格；没有改动时也会提示。
- 改过的索引在每种引擎上都能保存。
- 添加字段 / 唯一键 / 检查 时新行以空名创建、滚动到可见位置，直接输入即可。
- 索引的 字段 编辑器不再跑出窗口，索引类型 列不再被截断。
- 新建表在命名前也能预览 SQL。

## [0.0.12] - 2026-10-15

### 新增

- 「选项 → 关于」新增 **更新日志** 区块：检测到新版本后显示该版本的日志（跟随界面语言，即安装后能
  看到的内容），当前已是最新版本时整块不显示。仓库同时加入中英文更新日志，发布任务按版本段落生成
  Release 说明（缺少该版本段落则发布失败）。
- SQL 补全支持模糊匹配：精确、前缀、包含以及子序列都能命中，最贴近的候选排在前面；`FROM` / `JOIN` /
  `INTO` / `UPDATE` / `TABLE` 之后优先列出表，日常关键字（按常用程度排序）排在其余关键字之前；`Tab`
  接受高亮的候选（弹窗未打开时仍插入缩进）。
- 查询编辑器的运行快捷键可在「选项 → **快捷键**」页配置：点击输入框后按下新的组合键，确定即生效
  （默认恢复 Navicat 的 Ctrl+R / Ctrl+Shift+R）。Ctrl+R 运行整段，Ctrl+Shift+R 只运行选中内容，
  Ctrl+Enter 仍可作为运行整段的别名。

### 修复

- 网格单元格与表头增加 6px 左右内边距，值不再紧贴上一列的分隔线与相邻文本（issue #5）。
- MySQL 账号编辑器会列出账号仅持有登记的数据库（`GRANT USAGE ON db.* WITH GRANT OPTION`），与
  Navicat 及 `SHOW DATABASES` 的结果一致。
- **关闭连接** 会一并关闭该连接的账号编辑窗口与 **对象权限** 窗口，并清空 用户 列表，不会再留下在
  失效连接上编辑账号的窗口。

## [0.0.11] - 2026-10-15

### 新增

- 网格 **字段筛选** 弹窗：隐藏、拖动排序、搜索字段，并提供 重置 / 全选 / 反选；所有改动先落在
  草稿上，只有 确定 才生效，且该布局按 连接 / 数据库 / 表 记忆。
- 网格表头可显示字段注释与数据类型，由「选项」窗口新增的 **数据** 页控制
  （展示备注 / 展示类型，默认均关闭）。

### 修复

- 字段筛选改为仅在 确定 时应用草稿（取消 / 点击空白处丢弃），图标状态更简洁，弹窗更高，
  反选不会再隐藏最后一个可见字段。
- 连接树的 **刷新** 会重新拉取已展开数据库的表与函数，外部改动可以即时看到。
- 「运行 SQL 文件」在 Tokio 运行时内释放固定会话，脚本结束时不再崩溃。
- 只读错误信息与 SQL 文本支持选中复制；鼠标移出后子菜单浮层自动关闭；筛选器与连接树交互优化；
  空网格渲染为一张完整的空表。

## [0.0.10] - 2026-10-14

### 新增

- 连接树多选、拖动到分组，以及连接菜单中的 **导入连接**
  （RustGrid / Navicat / DBX）与 **导出连接**。
- macOS 打包为 `.app`，带 Dock 图标，更新器以整体替换的方式升级该 bundle。

### 修复

- 拖动滚动条滑块时，网格保持原有选区。
- 切换语言时搜索框占位符同步翻译。
- 文档：README 增加截图网格。

## [0.0.9] - 2026-10-13

### 修复

- 网格光标滚轮、单行单元格、备份暂停，以及多行删除。

## [0.0.8] - 2026-10-13

### 新增

- 按连接设置环境颜色（红 / 黄 / 绿），着色连接树节点及其整棵子树，并同步着色该连接的每个标签页。

### 修复

- 账户编辑器中，认证插件变化时必须输入新密码。

## [0.0.7] - 2026-10-12

### 变更

- 升级 gpui-kit 至 0.7.3 并采用其新组件。

### 修复

- 自定义标题栏避开 macOS 原生窗口按钮。

## [0.0.6] - 2026-10-12

### 新增

- 按引擎渲染的连接页与引擎专属选项（常规 / TLS / 隧道 / 高级），由驱动描述符驱动。
- 转储 SQL 文件、运行 SQL 文件，每个脚本固定一个会话，并带实时日志框。
- 连接分组（嵌套、重命名、删除、拖动排序）与表格多行删除。
- 数据库转储 / 运行 SQL 文件、双击 schema，以及弹窗与日志相关修复。

### 修复

- 连接类型紧贴其控制的字段；转储每批都重复 INSERT 表头；复制日志按钮位置；运行日志的记录数。

## [0.0.5] - 2026-10-10

### 修复

- 切换主标签页时保留连接树选中项，收敛 schema 对象显示，加宽筛选下拉框。
- PostgreSQL：将 `"char"` 目录列按文本解码。

## [0.0.4] - 2026-10-10

### 新增

- 自更新支持实时下载进度。

### 修复

- schema 判断、更清爽的界面外观，以及方向键单元格导航。
- 网格粘贴到新行、备份弹窗细节，以及搜索框。

## [0.0.3] - 2026-10-09

### 新增

- 账户编辑器新增 MySQL **高级** 区块，支持 SSL / REQUIRE。

### 变更

- 交互体验整体重做并更新应用图标；修复表设计器编辑问题。

### 修复

- 解码无符号的 `password_lifetime` 列；备份配置重命名；只显示适用的 schema 操作。

## [0.0.2] - 2026-10-09

### 新增

- 与引擎相关的账户与权限管理：SQL Server 用户映射、安全对象与完整登录属性，服务器权限支持
  `WITH GRANT OPTION`。
- 连接树中可展开 / 折叠 schema，并高亮当前展开的 schema。

### 修复

- 带保护判断的 `CREATE USER` 与服务器级授权在 `master` 中执行；服务器安全对象矩阵对齐与
  grant/deny 循环切换；服务器权限表格中列重叠。

## [0.0.1] - 2026-10-08

首个版本。

### 新增

- Cargo workspace 骨架：与引擎无关的 `rustgrid-core`、MySQL 驱动、配置存储与 GPUI 应用；
  采用 Apache-2.0 许可。
- 连接管理（新建 / 编辑 / 删除、连接、密码提示、加密密钥存储）与数据库管理（字符集 / 排序规则）。
- 表与视图：分页且可就地编辑的网格 —— 插入行、Excel 式多区域选择、排序、筛选器构建器、
  可调列宽，以及选中数值单元格求和。
- SQL 编辑器：语法高亮、关键字 / 表名补全、美化 SQL、解释、保存命名查询、多结果标签页，
  以及 Extract SQL 窗口。
- 备份 / 还原（RustGrid 自有 `.rgbak` 容器），以及导入 / 导出向导
  （Excel / CSV / TXT / `.xlsx` / `.sql`）。
- 用户与权限管理、存储例程与视图设计器，以及所有列表页共用的资源管理器式列表交互。
- 驱动：MySQL / MariaDB、SQLite、SQL Server、PostgreSQL、Oracle，以及运行时加载的通用
  ODBC 引擎（DB2、达梦 等）。
- gpui-kit / shadcn 外观，浅色、深色、跟随系统主题，支持英文与简体中文。
- GitHub Releases 便携版构建与自动更新。

[0.0.11]: https://github.com/yisier/rustgrid/releases/tag/v0.0.11
[0.0.10]: https://github.com/yisier/rustgrid/releases/tag/v0.0.10
[0.0.9]: https://github.com/yisier/rustgrid/releases/tag/v0.0.9
[0.0.8]: https://github.com/yisier/rustgrid/releases/tag/v0.0.8
[0.0.7]: https://github.com/yisier/rustgrid/releases/tag/v0.0.7
[0.0.6]: https://github.com/yisier/rustgrid/releases/tag/v0.0.6
[0.0.5]: https://github.com/yisier/rustgrid/releases/tag/v0.0.5
[0.0.4]: https://github.com/yisier/rustgrid/releases/tag/v0.0.4
[0.0.3]: https://github.com/yisier/rustgrid/releases/tag/v0.0.3
[0.0.2]: https://github.com/yisier/rustgrid/releases/tag/v0.0.2
[0.0.1]: https://github.com/yisier/rustgrid/releases/tag/v0.0.1
