# Server Explorer

A Rust/Axum Windows Explorer-inspired, browser-based, read-only view of the VPS filesystem. It replaces the FileRise UI at `/files/` while authenticating against the existing FileRise `users.txt` bcrypt hashes. The password is never copied into this project or the deployment files.

## Scope and security

- The host root is mounted at `/srv/server` with writes enabled so the authenticated user can upload files and create folders anywhere in the browsable tree. The app does not overwrite existing files. Cut/paste moves an item; copy/paste duplicates it. Paste refuses name conflicts, and symbolic links are not copied or moved.
- The container filesystem is read-only. It has `DAC_READ_SEARCH` and `DAC_OVERRIDE` so it can read the full host tree and create new files/directories where requested. `/proc`, `/sys`, `/dev`, and `/run` are not browsable or writable.
- The app is reachable only through the existing HTTPS Nginx route and its login screen. It does not bind a public host port.
- Directory listing, upload streaming, and file streaming use Tokio async I/O. Recursive folder sizes are scanned on blocking workers and cached in memory for an hour; the UI asks for up to three sizes concurrently.
- The command bar supports Ctrl-click multi-selection and Ctrl+C, Ctrl+X, Ctrl+V for copy, cut, and paste.
- `/proc`, `/sys`, `/dev`, and `/run` are omitted because they expose virtual process/device/runtime state rather than normal files. Symbolic links are shown but never followed.
- This grants the signed-in users visibility into host secrets and configuration files (including hidden files). Keep the existing credentials private and strong.

## Deployment

The separate Compose service binds `127.0.0.1:8788` and uses `/home/ubuntu/filerise/users/users.txt` read-only for authentication. The old FileRise container is removed during replacement; its data directory is kept so the login hashes remain available.

To redeploy from the VPS checkout, copy this directory to `/home/ubuntu/server-explorer`, then run `docker compose up --build -d` there. Nginx already routes `/files/` to `127.0.0.1:8788`.

## Install on a phone

Open `https://samyak-burnure.duckdns.org/files/` in the phone browser and sign in. Tap **Install app** in the header, or use the browser menu and choose **Install app** / **Add to Home screen**. Server Explorer is a PWA with a cached app shell; file operations and file contents still require an internet connection to the VPS.
