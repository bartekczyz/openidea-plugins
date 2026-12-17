Tunnel
======

An [OpenIDEA](https://github.com/l0ng-ai/openidea) plugin that shares a local port or URL with a public link through a tunnel CLI. Cloudflare quick tunnels (`cloudflared`) for now.

Status: scaffold. The commands are declared; they are implemented in later changes.

Requirements: OpenIDEA 0.1.59 or newer (plugin API 1.22) and `cloudflared` on PATH.

Permissions
-----------

| Capability | Why |
|---|---|
| `project.read` | Finds the project's root folder to run tunnels from and to stop them when the project closes. |
| `storage` | Remembers the last port you shared. |
| `clipboard` | Copies a tunnel's public URL on request. |
| `events` | Stops a project's tunnels when the project closes. |
| `process:cloudflared` (optional) | Runs cloudflared to open a quick tunnel to your local port. |
| `fs.read:` cloudflared config folders (optional) | Detects a cloudflared config with ingress rules, which would change what a quick tunnel serves. |
