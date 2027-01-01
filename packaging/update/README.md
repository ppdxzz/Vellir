# 桌面端更新签名

未配置密钥时，标签发布仍只提供 DMG、ZIP 和 `SHA256SUMS.txt`。启用应用内安装需要先发布一个内置公钥的版本。旧版用户首次需手动升级，此后保持同一密钥对。

## 首次配置

已有正式密钥时沿用原密钥。私钥应保存在仓库外，目录权限设为 `700`，文件权限设为 `600`。请另做加密离线备份。不要提交私钥、打印到日志或粘贴进聊天。

1. 在 **Settings → Environments** 创建 `release`，选择 **Selected branches and tags**，只允许类型为 **Tag** 的 `v*`，关闭管理员跳过保护。发布任务引用该环境，构建任务只读取公钥。
2. 在 **Settings → Secrets and variables → Actions → Variables** 设置仓库变量 `VELLIR_UPDATE_PUBLIC_KEY`。取 Ed25519 原始公钥的 64 位小写十六进制值。
3. 在 **Settings → Environments → release → Environment secrets** 设置 `VELLIR_UPDATE_PRIVATE_KEY`，值为完整的多行 PEM。保持仓库和组织级别没有同名密钥，以免失去环境隔离。
4. 此个人仓库的工作流只允许所有者发起或重跑发布。环境的标签过滤仅限制部署，无法限制谁可以创建或改写标签。有条件时请另为 `v*` 创建标签规则集并开启审批。严格控制仓库写入权限，发布前检查标签指向的代码，特别是工作流和签名脚本。

仅在首次创建新签名身份时使用以下命令。先将 `VELLIR_SIGNING_DIR` 设为仓库外的新目录绝对路径。若目录已存在则停止，避免覆盖旧密钥。需要已登录的 GitHub CLI 和支持 Ed25519 的 OpenSSL 3 或更高版本。

```sh
(
  set -eu
  umask 077
  mkdir -m 700 "$VELLIR_SIGNING_DIR"
  cd "$VELLIR_SIGNING_DIR"
  /opt/homebrew/bin/openssl genpkey -algorithm ED25519 -out vellir-update.pem
  pub=$(/opt/homebrew/bin/openssl pkey -in vellir-update.pem -pubout -outform DER | tail -c 32 | xxd -p -c 32)
  test "${#pub}" -eq 64
  gh secret set VELLIR_UPDATE_PRIVATE_KEY --repo ppdxzz/Vellir --env release < vellir-update.pem
  gh variable set VELLIR_UPDATE_PUBLIC_KEY --repo ppdxzz/Vellir --body "$pub"
)
```

只配置一项、密钥不匹配或更新包缺失都会中止发布。更新签名独立于平台代码签名，现有 macOS 临时签名和 Windows 免安装方式保持不变。

## 后续发布

同步 `Cargo.toml`、`Cargo.lock` 和 `website/version.txt` 的版本。中英文 README 和官网共用 `website/assets/screenshots/`，仅在界面变化时按需替换截图。官网下载链接根据 GitHub 最新正式版自动生成。

在 `CHANGELOG.md` 按 `## [v主版本.次版本.补丁版本] - YYYY-MM-DD` 的格式写标题和简体中文列表。应用显示前 12 条，每条最多 120 个字符，GitHub 保留完整说明。

推送与版本一致的 `v` 标签后，已配置签名的发布任务会额外上传两份 macOS `.tar.gz`、一份 Windows `.exe` 和 `Vellir-update.txt`。清单首行是 Ed25519 签名的小写十六进制文本。第一个 LF 后的所有字节都是签名原文，包含版本、日期、文件名、字节数、SHA-256 和更新说明。

先确认 GitHub Release 已公开，两个 DMG、Windows ZIP 和 `SHA256SUMS.txt` 均可下载，再部署官网。客户端会读取官网的 `version.txt`，提前部署会让客户端在安装包就绪前看到新版本。

客户端匿名访问 GitHub Releases 的清单和更新包。源仓库为私有时，外部用户无法通过该地址下载。对外分发前需提供客户端可以访问的发布地址，切勿在应用中写入 GitHub 令牌。
