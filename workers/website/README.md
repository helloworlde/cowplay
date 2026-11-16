# CowPlay 官网

纯 HTML/CSS/JavaScript，使用 Cloudflare Workers Static Assets；无服务端脚本与新增运行依赖。

首页采用 Beszel 风格的深色背景、蓝色主按钮、产品主图与清晰分区。内容保留功能、连接方式、一行安装、使用要求，CarPlay Ultra 位于末尾。首图为界面合成示意，不代表实车运行结果。安装脚本、Ultra 页面与更新路由分别保留。

## 本地预览与验证

在此目录使用 Wrangler 4.162.0：

```sh
wrangler dev --ip 127.0.0.1 --port 8791
wrangler deploy --dry-run
```

发布前检查桌面与窄屏显示、安装命令复制、链接和图片加载。网页只复制命令，不执行安装。`public/install.sh` 保留公钥指纹、APK 签名校验及已有安装保护；不要在开发电脑上执行安装脚本。

## 部署

官网 Worker 为 `cowplay-website`，路由为 `cowplay.hellowood.dev/*`。先验证现有 Cloudflare 认证与账户，再运行 `wrangler deploy`。账户信息通过部署环境提供，不把凭据写入仓库。

`cowplay.hellowood.dev/updates/*` 属于独立更新 Worker，不更改它，也不改 DNS、Access 或 Bot Fight Mode。安全响应头保存在 `public/_headers`。部署产物仅为 `public/`，本地检查记录不上传。
