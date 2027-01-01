# 临时分享（temp-share）

![首页](docs/preview-home.png)

![下载成功](docs/preview-success.png)

自己写的临时文件分享：**安卓 App 上传和管理，网页只提供下载**。传一个文件得到一个链接，可设**有效期限**、**下载次数**、**访问密码**；过期或用完自动删除文件。

- 线上地址：**https://wjlwjl2012.fun/share/**（网页仅提供下载说明与文件下载；`/share/app.apk` 仍可直接访问安装 App，但页面不展示入口）
- 技术栈：服务端 Rust（axum + tokio + rusqlite/SQLite），前端单页内嵌在二进制里；安卓端 Java 原生（无第三方库）
- 部署位置：云服务器（Rocky Linux 10），systemd 服务 `temp-share`，监听 `127.0.0.1:8765`，由 nginx 以 `/share/` 路径反代

## 功能

**安卓 App（上传 + 管理）**

- 系统文件选择器选文件，上传带进度条
- 有效期限：1 小时 / 1 天 / 3 天 / 7 天
- 可下载次数：1 次（阅后即焚）/ 3 次 / 10 次 / 不限
- 访问密码（选填，PBKDF2-SHA256 10 万轮存哈希）
- 上传成功给分享链接，可复制 / 系统分享 / 打开查看页
- 「管理」页列出未过期文件（大小、剩余次数、已下载次数、剩余时间），可复制链接或删除
- 「设置」页可改服务器地址与上传令牌（已内置默认值，开箱即用）
- 分享链接走的是 `/s/{id}` 页面，接收方无需安装 App，浏览器打开即可输入密码并下载

**网页端（只读 + 下载）**

- 首页只展示下载说明（**不出现任何 App / 安卓下载入口**），**不提供任何上传 / 管理界面**
- `/s/{id}` 展示文件名、大小、剩余时间、剩余下载次数；有密码先验证；点击下载
- 点击下载后轮询服务端确认次数变化（或一次性文件已销毁），页面切换为「下载成功」结果页：一次性文件提示已销毁并给「返回首页」，多次/不限文件显示剩余次数并可「继续查看文件」；若浏览器跳走后再回到该链接，凭 sessionStorage 标记同样识别为下载成功
- 无删除入口、无管理参数

**服务端**

- 上传 / 列表 / 删除接口必须带 `X-Upload-Token`（令牌只在 App 里，网页端拿不到也传不了）
- 自动清理：下载时惰性检查 + 后台每 30 秒清理过期/用尽文件；启动时清理孤儿文件
- 限额：单文件 200MB、总量 5GB、每 IP 每小时 30 次上传、最长 7 天
- 安全：下载强制 `attachment` + `application/octet-stream` + `nosniff`；文件名清理路径穿越；页面带 CSP；接口错误统一 JSON；密码只存哈希

## 目录

```
temp-share/
├── Cargo.toml
├── src/main.rs                 # 服务端全部逻辑（路由、上传令牌、列表、下载、清理、限流）
├── static/index.html           # 网页：下载说明页 + 查看页（编译时内嵌进二进制）
├── android/                    # 安卓 App 源码与构建脚本
│   ├── AndroidManifest.xml
│   ├── res/layout/activity_main.xml
│   ├── res/values/ res/drawable/
│   ├── src/fun/wjlwjl2012/tempshare/MainActivity.java
│   ├── src/fun/wjlwjl2012/tempshare/Api.java
│   ├── build.sh                # aapt2 + javac + d8 + zipalign + apksigner 一键打包
│   ├── keystore/tempshare.keystore
│   └── temp-share.apk          # 构建产物（1.0，versionCode 1）
├── docs/                       # 界面预览图
└── README.md
```

## 本地运行

```sh
cd /workspace/项目/temp-share
UPLOAD_TOKEN=你的令牌 cargo run --release
# 默认监听 127.0.0.1:8765，数据在 ./data
```

浏览器打开 http://127.0.0.1:8765/ （只显示下载说明页，上传需用 App 或带令牌调接口）。

## 环境变量

| 变量 | 默认 | 说明 |
|---|---|---|
| `PORT` | `8765` | 监听端口 |
| `BIND` | `127.0.0.1` | 监听地址 |
| `DATA_DIR` | `data` | 数据目录（`share.db`、`files/`、`tmp/`、可选 `app.apk`） |
| `BASE_PATH` | 空 | 反向代理子路径，如 `/share` |
| `PUBLIC_BASE` | 空 | 生成链接用；不设时按 `Host` + `X-Forwarded-Proto` 推断 |
| `UPLOAD_TOKEN` | 空 | **上传与管理令牌**；为空时上传/列表/删除全部 403（网页只读） |
| `MAX_FILE_MB` | `200` | 单文件上限（MB） |
| `MAX_TOTAL_MB` | `5120` | 总占用上限（MB），超出 507 |
| `MAX_EXPIRE_HOURS` | `168` | 有效期上限（小时） |
| `RATE_UPLOAD_PER_HOUR` | `30` | 每 IP 每小时上传次数，超出 429 |

## 接口

所有接口带 `BASE_PATH` 前缀（线上为 `/share`）。

| 方法 | 路径 | 鉴权 | 说明 |
|---|---|---|---|
| `GET` | `/`、`/s/{id}` | 无 | 单页：首页（下载说明 + App 入口）/ 查看页 |
| `GET` | `/app.apk` | 无 | 下载安卓安装包（读 `DATA_DIR/app.apk`，不存在则 404） |
| `POST` | `/api/upload` | `X-Upload-Token` | multipart：`file`、`expires`（秒）、`max_downloads`（0=不限）、`password`（可选）→ `{id,name,size,expires_at,max_downloads,url,download_url}` |
| `GET` | `/api/list` | `X-Upload-Token` | 管理端：`{count, files:[{id,name,size,created_at,expires_at,max_downloads,downloads,remaining,url}]}` |
| `DELETE` | `/api/file/{id}` | `X-Upload-Token` | 删除文件，返回 `{"ok":true}` |
| `GET` | `/api/info/{id}?pwd=` | 无（有密码需 `pwd`） | 文件信息；401 需密码、403 密码错、404 不存在、410 过期/已下完 |
| `GET` | `/d/{id}?pwd=` | 无（有密码需 `pwd`） | 下载附件；开始下载即计次，达到次数后立即删记录与文件 |
| `GET` | `/health` | 无 | `{ok,files,bytes,max_file_mb,has_app,upload_enabled,time}` |

## 安卓 App

- 包名 `fun.wjlwjl2012.tempshare`，版本 1.0（versionCode 1），minSdk 24 / targetSdk 34
- 默认连 `https://wjlwjl2012.fun/share`，上传令牌默认值为空；构建前在 `MainActivity.java` 的 `DEFAULT_TOKEN` 填入自己的令牌，或安装后在「设置」页填写
- 只用系统文件选择器（SAF），**不需要存储权限**，只需 INTERNET
- 构建（需要 JDK + Android build-tools/平台包，本机放在 `/opt/android-sdk`）：

```sh
cd /workspace/项目/temp-share/android && ./build.sh
# 产物：android/temp-share.apk（aapt2 → javac → d8 → zipalign → apksigner 签名）
```

- 签名密钥：自行用 `keytool` 生成 `android/keystore/tempshare.keystore`（别名 `tempshare`，口令自己设置并填进 `build.sh`）；密钥文件与口令不入库。**以后发新版必须继续用这把密钥签名**，否则手机上无法覆盖安装。
- 发布新版：重新 `./build.sh`，把 `temp-share.apk` 传到服务器 `/opt/temp-share/data/app.apk`（`chown tempshare:tempshare`），首页按钮与 `/share/app.apk` 立即生效。
- 说明：令牌内置在 APK 里，适合个人自用；若令牌泄露，改服务端 `UPLOAD_TOKEN` 并重新构建 App 即可。改令牌方法见下。

## 线上部署（2027-01-01 已部署）

| 项 | 值 |
|---|---|
| 访问地址 | https://wjlwjl2012.fun/share/（复用现有域名证书，HTTP/2） |
| 安卓安装包 | https://wjlwjl2012.fun/share/app.apk |
| 上传令牌 | `<UPLOAD_TOKEN>`（服务端 `UPLOAD_TOKEN`，App 内默认值） |
| 运行用户 | `tempshare`（系统账号，无登录 shell） |
| 程序 | `/opt/temp-share/temp-share` |
| 数据 | `/opt/temp-share/data`（`share.db`、`files/`、`tmp/`、`app.apk`） |
| 服务 | `systemctl status temp-share` / `journalctl -u temp-share -f` |
| 监听 | `127.0.0.1:8765`（仅本机，公网只经 nginx） |

`/etc/systemd/system/temp-share.service`：

```ini
[Unit]
Description=Temp Share (临时文件分享)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=tempshare
Group=tempshare
WorkingDirectory=/opt/temp-share
Environment=DATA_DIR=/opt/temp-share/data
Environment=PORT=8765
Environment=BIND=127.0.0.1
Environment=BASE_PATH=/share
Environment=UPLOAD_TOKEN=<UPLOAD_TOKEN>
Environment=MAX_FILE_MB=200
Environment=MAX_TOTAL_MB=5120
Environment=MAX_EXPIRE_HOURS=168
Environment=RATE_UPLOAD_PER_HOUR=30
ExecStart=/opt/temp-share/temp-share
Restart=always
RestartSec=2
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=full
ProtectHome=true
ReadWritePaths=/opt/temp-share/data

[Install]
WantedBy=multi-user.target
```

nginx（`/etc/nginx/conf.d/essay.conf` 的 443 server 内，`location /` 之前）：

```nginx
    location = /share {
        return 301 /share/;
    }
    location /share/ {
        client_max_body_size 205m;
        proxy_pass http://127.0.0.1:8765;
        proxy_http_version 1.1;
        proxy_set_header Host              $host;
        proxy_set_header X-Real-IP         $remote_addr;
        proxy_set_header X-Forwarded-For   $remote_addr;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Connection        "";
        proxy_request_buffering off;
        proxy_read_timeout 600s;
        proxy_send_timeout 600s;
        # 后端已发 nosniff / Referrer-Policy，隐藏后由本块统一重发，避免重复头
        proxy_hide_header X-Content-Type-Options;
        proxy_hide_header Referrer-Policy;
        add_header Strict-Transport-Security "max-age=31536000" always;
        add_header X-Content-Type-Options "nosniff" always;
        add_header X-Frame-Options "SAMEORIGIN" always;
        add_header Referrer-Policy "no-referrer" always;
        add_header Permissions-Policy "geolocation=(), microphone=(), camera=()" always;
        access_log /var/log/nginx/share.access.log;
        error_log  /var/log/nginx/share.error.log;
    }
```

更新服务端程序：

```sh
cd /workspace/项目/temp-share && cargo build --release
scp target/release/temp-share wjlwjl:/opt/temp-share/temp-share.new
ssh wjlwjl "mv -f /opt/temp-share/temp-share.new /opt/temp-share/temp-share \
  && chown tempshare:tempshare /opt/temp-share/temp-share && chmod 755 /opt/temp-share/temp-share \
  && systemctl restart temp-share && sleep 1 && systemctl is-active temp-share"
```

更新 APK：

```sh
cd /workspace/项目/temp-share/android && ./build.sh
scp temp-share.apk wjlwjl:/opt/temp-share/data/app.apk
ssh wjlwjl "chown tempshare:tempshare /opt/temp-share/data/app.apk"
```

更换上传令牌：改 `/etc/systemd/system/temp-share.service` 里的 `UPLOAD_TOKEN` → `systemctl daemon-reload && systemctl restart temp-share` → 改 `android/src/fun/wjlwjl2012/tempshare/MainActivity.java` 的 `DEFAULT_TOKEN` 并重新构建、上传 APK。

## 已验证

- 服务端令牌模式自测（22/23，唯一失败是断言写了动态 URL 字面量，浏览器已确认正常）：网页首页无上传表单、无令牌上传 403、错令牌 403、带令牌上传/列表/删除正常、旧 `X-Delete-Token` 方式 403、无 `manage_url` 返回、下载与一次性销毁正常、未配置令牌时全部 403
- 按 App 生成的 multipart 字节格式模拟上传、密码查看、列表、删除：全部通过
- 线上外网回归 15 项全过：说明页、health（`has_app=true`、`upload_enabled=true`）、`app.apk` 下载 MD5 一致、上传鉴权、列表、删除、下载、主站不受影响
- 无头浏览器验证线上页面：App 按钮可见且指向 `/share/app.apk`、页面无上传控件、查看页可下载文件、无 JS 报错
- 下载成功页自测 15 项全过：一次性文件下载后显示「下载成功」+「已下载并销毁」并返回 404、多次文件显示剩余次数且「继续查看文件」回到文件页、不限次数、密码文件、下载完成后重新进入链接仍识别为成功、未下载时保持文件页、无 JS 报错
- 安卓 APK：aapt2 解析包名/版本/权限正常，v2/v3 签名校验通过；本机无 KVM 无法起模拟器，未做真机运行验证
