# 安装与首次启动

RustGrid 是单个原生可执行文件：不需要安装器，也不需要额外的运行时。点击下方按钮直接下载对应平台的压缩包，解压后直接运行 `RustGrid`。

<DownloadMenu />

![新建连接时选择数据库类型](./assets/zh/engines.png)

## 选择安装包

| 平台 | 包 | 说明 |
| --- | --- | --- |
| Windows 10/11 | `.zip`（x64 或 arm64） | 只有一个 `RustGrid.exe`；ODBC 驱动管理器只在用到时加载。 |
| macOS 13+ | `.tar.gz`（内含 `RustGrid.app`，Intel 与 Apple Silicon） | 未签名构建；首次启动需右键 → **打开**。 |
| Linux x64 / arm64 | `.tar.gz` | 单个可执行文件；除桌面环境常规 GTK 库外没有额外依赖。 |

下载包约 10 MB。主题、连接、保存的查询和备份都放在系统配置目录，而不是可执行文件旁边。

各数据库支持的服务端版本见[支持的引擎](./engines.html)：MySQL 5.1+、MariaDB 10.0+、PostgreSQL 9.3+、SQL Server 2008 R2+、Oracle 19c+、SQLite 3.x、ClickHouse 23.9+、Redis 2.8+、MongoDB 3.6+。

## 包管理器

也可以用包管理器安装并更新 RustGrid。

**Windows —— [Scoop](https://scoop.sh/)：**

```powershell
scoop bucket add rustgrid https://github.com/yisier/scoop-rustgrid
scoop install rustgrid
```

**macOS 与 Linux —— [Homebrew](https://brew.sh/)：**

```bash
brew install yisier/rustgrid/rustgrid
```

之后用 `scoop update rustgrid` 或 `brew upgrade rustgrid` 更新。macOS 上 Homebrew 会把 `RustGrid.app` 装到其前缀目录下，并在 `PATH` 中添加 `rustgrid` 启动命令。

## 建立第一个连接

1. 点击工具栏 **新建连接**，选择数据库类型，第一次使用建议选 MySQL。
2. 填写主机、端口和用户名。数据库可留空；SQLite 改为选择文件路径，ODBC 则填写驱动或连接字符串。
3. 先点 **测试连接** 检查配置，再点 **保存并连接**。如果没有勾选记住密码，连接时会弹出密码输入框。

只有在勾选 **记住密码** 时才会保存密码，而且密码会写入加密的密钥库，不会写进连接配置。完整表单见 [连接](./connections.html)。

## 接下来做什么

- 在左侧连接树展开数据库，选中一张表并双击，表会以分页网格的形式在新标签页打开。
- 点击 **新建查询**，对当前连接和数据库执行 SQL。
- 打开 **备份**，在做大改动之前生成一个 `.rgbak` 文件。
- 使用 **同步** 比较两个数据库，并在写入前逐条预览差异。

## 更新与卸载

打开 **选项 → 关于** 可以查看当前版本、选择更新源（GitHub 或 CNB）、检查新版本并阅读该版本的更新日志。应用会从所选更新源下载与当前平台匹配的安装包并原地更新。

要卸载 RustGrid，删除可执行文件或 `.app` 应用包即可。如果还想删除连接、保存的查询和备份，再单独删除配置目录。

::: tip 平台提示
macOS 构建未签名，被隔离的下载首次启动需要右键 **打开**。被隔离的副本也无法自我更新，需要先移出隔离。Linux 不需要额外服务；Windows 只有真正创建 ODBC 连接时才需要安装 ODBC 驱动。
:::
