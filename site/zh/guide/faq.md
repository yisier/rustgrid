# 常见问题

## 不勾选 TLS/SSL 能连接 MySQL 8 吗？

可以。MySQL 8 账号默认使用 `caching_sha2_password`。服务端缓存命中时走快速认证，缓存未命中时（首次连接、重启后、执行 `FLUSH PRIVILEGES` 或修改密码后）会要求客户端用服务器的 RSA 公钥加密密码后再做完整认证。RustGrid 会自动完成这一步：向服务器请求公钥并用它加密密码（效果等同 `mysql --get-server-public-key`），所以不勾选 **使用 TLS/SSL** 也能连接（[issue #165](https://github.com/yisier/rustgrid/issues/165)）。

- 0.1.32 及更早版本没有内置 RSA 支持，会报 `RSA auth backend disabled ... or use TLS`；升级后即可，或临时勾选 **使用 TLS/SSL**（“要求”模式接受 MySQL 8 的自签证书）。
- 该能力与 TLS 页里的 **明文密码认证** 开关无关：后者只在服务器明确要求 `mysql_clear_password` 插件（如 PAM、LDAP）时启用。
- 明文连接下，RSA 只保护密码不被被动嗅探，不验证服务器身份；需要防中间人攻击时仍应开启 TLS/SSL。
