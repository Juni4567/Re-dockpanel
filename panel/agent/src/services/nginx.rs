use crate::routes::nginx::SiteConfig;
use std::sync::Arc;
use tera::{Context, Tera};
use crate::safe_cmd::safe_command;

pub struct CmdOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// The directory nginx will actually serve for a site, given its runtime.
///
/// This is not the site directory. Every template renders
/// `root {{ root }}/{{ domain }}/public` for the static and PHP runtimes, and
/// only the runtimes that proxy to a process are served from the site directory
/// itself. It lives here because two callers need the same answer and used to
/// disagree: `put_site` created the `public` subdirectory, while the migration
/// importer copied the imported site's files one level above it and then
/// deleted `public` on its way past — so every import produced a vhost whose
/// document root did not exist.
/// The one sentence that identifies the filler page as ours.
///
/// It is a constant rather than a literal at each site because the page is
/// WRITTEN when a site is created and READ back when a git deploy has to decide
/// whether a document root holds a real site or only our own filler. A deploy
/// that adopted a page it merely guessed was ours would delete an operator's
/// file, so the writer and the reader have to be the same string by
/// construction rather than by anyone remembering to update both.
pub const PLACEHOLDER_MARKER: &str = "Site is ready. Upload your files to replace this page.";

/// The filler page written into a new site's document root.
pub fn placeholder_page(domain: &str) -> String {
    format!(
r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>{domain} &mdash; Coming Soon</title>
    <style>
        * {{ margin: 0; padding: 0; box-sizing: border-box; }}
        body {{
            min-height: 100vh;
            display: flex;
            align-items: center;
            justify-content: center;
            background: radial-gradient(circle at 50% 20%, #1e2638 0%, #0d111a 100%);
            color: #e2e8f0;
            font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif;
            padding: 1.5rem;
            overflow-x: hidden;
        }}
        .container {{
            max-width: 680px;
            width: 100%;
            background: rgba(22, 27, 39, 0.75);
            backdrop-filter: blur(16px);
            -webkit-backdrop-filter: blur(16px);
            border: 1px solid rgba(255, 255, 255, 0.08);
            border-radius: 20px;
            padding: 3rem 2.5rem;
            box-shadow: 0 25px 50px -12px rgba(0, 0, 0, 0.5), 0 0 0 1px rgba(255, 255, 255, 0.05);
            text-align: center;
            position: relative;
        }}
        .badge {{
            display: inline-flex;
            align-items: center;
            gap: 0.5rem;
            background: rgba(34, 197, 94, 0.12);
            border: 1px solid rgba(34, 197, 94, 0.3);
            color: #4ade80;
            font-size: 0.8rem;
            font-weight: 600;
            text-transform: uppercase;
            letter-spacing: 0.08em;
            padding: 0.35rem 0.9rem;
            border-radius: 9999px;
            margin-bottom: 1.75rem;
        }}
        .pulse-dot {{
            width: 8px;
            height: 8px;
            background-color: #22c55e;
            border-radius: 50%;
            box-shadow: 0 0 0 0 rgba(34, 197, 94, 0.7);
            animation: pulse 2s infinite;
        }}
        @keyframes pulse {{
            0% {{ box-shadow: 0 0 0 0 rgba(34, 197, 94, 0.7); }}
            70% {{ box-shadow: 0 0 0 8px rgba(34, 197, 94, 0); }}
            100% {{ box-shadow: 0 0 0 0 rgba(34, 197, 94, 0); }}
        }}
        h1 {{
            font-size: 2.5rem;
            font-weight: 800;
            letter-spacing: -0.03em;
            color: #ffffff;
            margin-bottom: 0.75rem;
            word-break: break-word;
        }}
        .subtitle {{
            font-size: 1.15rem;
            color: #94a3b8;
            margin-bottom: 2rem;
            line-height: 1.6;
        }}
        .grid {{
            display: grid;
            grid-template-columns: repeat(auto-fit, minmax(130px, 1fr));
            gap: 1rem;
            margin-bottom: 2.25rem;
            text-align: left;
        }}
        .card {{
            background: rgba(30, 41, 59, 0.5);
            border: 1px solid rgba(255, 255, 255, 0.05);
            border-radius: 12px;
            padding: 1rem;
        }}
        .card-label {{
            font-size: 0.72rem;
            color: #64748b;
            text-transform: uppercase;
            font-weight: 700;
            letter-spacing: 0.05em;
            margin-bottom: 0.25rem;
        }}
        .card-value {{
            font-size: 0.95rem;
            font-weight: 600;
            color: #f1f5f9;
        }}
        .instructions {{
            background: rgba(15, 23, 42, 0.6);
            border: 1px dashed rgba(255, 255, 255, 0.15);
            border-radius: 12px;
            padding: 1.25rem;
            font-size: 0.88rem;
            color: #cbd5e1;
            line-height: 1.6;
        }}
        .instructions strong {{
            color: #f87171;
        }}
        .marker-text {{
            margin-top: 0.5rem;
            font-size: 0.8rem;
            color: #64748b;
        }}
        footer {{
            margin-top: 2rem;
            font-size: 0.78rem;
            color: #475569;
        }}
    </style>
</head>
<body>
    <div class="container">
        <div class="badge">
            <span class="pulse-dot"></span>
            Domain Configured
        </div>
        <h1>{domain}</h1>
        <p class="subtitle">Coming Soon &mdash; Something exciting is in the works!</p>

        <div class="grid">
            <div class="card">
                <div class="card-label">Status</div>
                <div class="card-value" style="color: #4ade80;">Active</div>
            </div>
            <div class="card">
                <div class="card-label">Server</div>
                <div class="card-value">Nginx High-Perf</div>
            </div>
            <div class="card">
                <div class="card-label">SSL / TLS</div>
                <div class="card-value">Ready</div>
            </div>
            <div class="card">
                <div class="card-label">Storage</div>
                <div class="card-value">SSD Protected</div>
            </div>
        </div>

        <div class="instructions">
            <strong>Website Administrator Notice:</strong><br>
            Upload your web files to <code>/public</code> using the File Manager, FTP, or Git Deploy to replace this holding page.
            <div class="marker-text">{PLACEHOLDER_MARKER}</div>
        </div>

        <footer>
            Hosted securely &bull; Powered by DockPanel
        </footer>
    </div>
</body>
</html>"#,
        domain = domain,
        PLACEHOLDER_MARKER = PLACEHOLDER_MARKER
    )
}

/// Whether `path` is a file the panel itself wrote as filler.
///
/// Keyed on content, never on the name. `index.html` is the most ordinary
/// filename there is and an operator's own upload must never be mistaken for
/// ours; a file that cannot be read is, deliberately, not ours.
pub fn is_placeholder_page(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path)
        .map(|body| body.contains(PLACEHOLDER_MARKER))
        .unwrap_or(false)
}

pub fn document_root_for(site_dir: &str, runtime: &str) -> String {
    match runtime {
        "proxy" | "node" | "python" => site_dir.to_string(),
        _ => format!("{site_dir}/public"),
    }
}

/// The directory nginx actually reads site vhosts from, given which
/// convention this box's nginx package uses.
///
/// Debian/Ubuntu's nginx package ships `sites-available`/`sites-enabled`, and
/// `nginx.conf` includes only the latter. The RHEL family's nginx package has
/// **neither directory** — its `nginx.conf` includes `conf.d/*.conf` instead —
/// which `setup.sh::configure_nginx` already detects (`[ -d
/// /etc/nginx/sites-enabled ]`) when it places the PANEL's own vhost. Every
/// SITE vhost writer used to hardcode the Debian path independently instead of
/// sharing that same detection, so on a real RHEL box `/etc/nginx/sites-enabled`
/// never existed and every write failed `ENOENT` — no site of any runtime had
/// ever been creatable there.
///
/// Split from [`sites_dir`] the same way [`vhost_target_between`] is split
/// from [`vhost_target`]: the decision itself takes a plain bool, so a test
/// can exercise both conventions without needing nginx installed at all — a
/// bare `cargo test` runner has neither directory, which would make a version
/// that probed the filesystem directly pass or fail by accident of the
/// environment rather than by the code being right.
pub fn sites_dir_for(uses_sites_enabled: bool) -> &'static str {
    if uses_sites_enabled {
        "/etc/nginx/sites-enabled"
    } else {
        "/etc/nginx/conf.d"
    }
}

/// The directory nginx actually reads site vhosts from on THIS box.
pub fn sites_dir() -> &'static str {
    sites_dir_for(std::path::Path::new("/etc/nginx/sites-enabled").is_dir())
}

/// The directory a parked (disabled) site's vhost lives in, apart from the
/// live one — or the SAME directory as [`sites_dir_for`] when this box's
/// nginx has no separate one (the RHEL family). A caller scanning both
/// directories for a reference must skip the second scan when this returns
/// the same path as `sites_dir_for`, or it double-counts every match.
pub fn parked_dir_for(uses_sites_enabled: bool) -> &'static str {
    if uses_sites_enabled {
        "/etc/nginx/sites-available"
    } else {
        sites_dir_for(false)
    }
}

/// The directory a parked (disabled) site's vhost lives in on THIS box.
pub fn parked_dir() -> &'static str {
    parked_dir_for(std::path::Path::new("/etc/nginx/sites-enabled").is_dir())
}

/// Whether this box actually serves `domain` over HTTPS.
///
/// The panel used to assume it always did, and printed `https://` links and
/// monitor URLs on that assumption. That is wrong in two ordinary situations:
/// an operator terminating TLS at an external reverse proxy, whose origin
/// serves plain HTTP (issue #96), and any app or site whose certificate step
/// was skipped — including one where the deploy said so on screen.
///
/// The answer is not a guess. The agent wrote the vhost, and its own template
/// emits a `listen …443 ssl` line only when a certificate is in place, so the
/// file on disk is the record of what is being served. Traefik keeps the same
/// record in its dynamic route config, and is asked first because when it is
/// the proxy for a domain there is no nginx vhost to read.
pub fn domain_is_https(domain: &str) -> bool {
    if let Some(tls) = crate::services::traefik::route_is_tls(domain) {
        return tls;
    }
    let config_path = format!("{}/{domain}.conf", sites_dir());
    let Ok(config) = std::fs::read_to_string(&config_path) else {
        return false;
    };
    config.lines().any(|line| {
        let line = line.trim();
        line.starts_with("listen ") && line.contains("443") && line.contains("ssl")
    })
}

/// The two places a site's vhost can live, and which one a write reaches.
///
/// Disabling a site does not remove its vhost. It parks the real body beside the
/// live path and leaves a stub in its place, so nginx keeps answering on the
/// name while serving nothing. Only the live file is ever read by nginx, which
/// makes the choice between the two the difference between a site being on the
/// internet and not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VhostTarget {
    /// Nothing is parked for this domain, so the write goes into service.
    Live(String),
    /// The operator took this domain offline. Refresh the parked body and leave
    /// the stub serving; nginx never reads this path, so no reload is owed.
    Parked(String),
}

impl VhostTarget {
    pub fn path(&self) -> &str {
        match self {
            VhostTarget::Live(p) | VhostTarget::Parked(p) => p,
        }
    }

    /// True when the write reaches nginx — so a config test and a reload are
    /// owed, and only then may the caller say the site was configured.
    pub fn is_live(&self) -> bool {
        matches!(self, VhostTarget::Live(_))
    }
}

/// The listener and certificate directives of a rendered vhost, deduplicated and
/// indented ready to drop into another server block.
///
/// **The defect this closes, and it is the whole feature.** The maintenance
/// response written when a site is disabled hardcoded `listen 80;`, while every
/// template binds the server's own address whenever the panel knows it —
/// `listen 203.0.113.10:80;`. nginx attaches each server block to the listening
/// socket its directives name, and selects a name among the servers attached to
/// the socket a connection actually arrived on. So the maintenance block sat on
/// the wildcard socket and was never consulted for a request arriving on the
/// server's address: **the disabled site went on serving its own content, with
/// the panel reporting it disabled and the agent reporting success.**
///
/// Copying the addresses out of the body being parked, rather than naming them
/// here, means the response answers on exactly what the site answered on and
/// keeps doing so when the templates change. The certificate lines come too,
/// because a `listen …443 ssl` without them is a configuration nginx refuses —
/// and a site with a certificate has to be able to say it is disabled over
/// HTTPS, which is the only scheme its visitors are redirected to.
pub fn listener_lines(vhost: &str) -> String {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = String::new();
    for line in vhost.lines() {
        let t = line.trim();
        let wanted = t.starts_with("listen ")
            || t.starts_with("ssl_certificate ")
            || t.starts_with("ssl_certificate_key ");
        if wanted && !seen.contains(&t) {
            seen.push(t);
            out.push_str("    ");
            out.push_str(t);
            out.push('\n');
        }
    }
    out
}

/// Decide between an in-service path and a parked one.
///
/// Split from the domain-to-paths half so the decision itself is reachable from
/// a test: everything it depends on arrives as an argument except the single
/// filesystem question it exists to ask.
///
/// **The defect this closes.** Five writers rendered a complete vhost and each
/// named the in-service path directly. So an ordinary settings change — PHP
/// version, WAF mode, CSP, cache toggle, custom nginx, a git deploy, exposing a
/// container, provisioning a certificate — replaced the stub with a working
/// vhost and reloaded, putting a site the operator had deliberately taken
/// offline back on the internet, while the panel went on displaying it as
/// disabled. The unattended certificate-renewal loop did the same with nobody
/// watching. None of the five is a choke point the others pass through, so the
/// decision lives here rather than in any one of them.
///
/// It also repairs a second defect by construction. Re-enabling restores the
/// body frozen at the moment the site went offline, so every setting changed in
/// between was silently reverted — and a site that gained a certificate while
/// offline came back on plain HTTP, because the frozen body has no TLS listener.
/// Keeping the parked copy current means what comes back is the site as it is.
pub fn vhost_target_between(in_service: &str, parked: &str) -> VhostTarget {
    if std::path::Path::new(parked).exists() {
        VhostTarget::Parked(parked.to_string())
    } else {
        VhostTarget::Live(in_service.to_string())
    }
}

/// The in-service path and the parked path for a domain, given which
/// convention this box's nginx package uses. Split out for the same
/// filesystem-independence reason as [`sites_dir_for`].
///
/// The parked path only has to satisfy one property: nginx must never include
/// it. On Debian that's `sites-available` (nginx only reads `sites-enabled`);
/// the RHEL family has no such second directory, so the live and parked paths
/// share `conf.d`, distinguished by the `.disabled` suffix — nginx's own
/// `include conf.d/*.conf` cannot match a name ending in `.disabled`.
pub fn vhost_paths_for(domain: &str, uses_sites_enabled: bool) -> (String, String) {
    let dir = sites_dir_for(uses_sites_enabled);
    if uses_sites_enabled {
        (
            format!("{dir}/{domain}.conf"),
            format!("/etc/nginx/sites-available/{domain}.conf.disabled"),
        )
    } else {
        (
            format!("{dir}/{domain}.conf"),
            format!("{dir}/{domain}.conf.disabled"),
        )
    }
}

/// The in-service path and the parked path for a domain, in that order.
///
/// One spelling, because three call sites building these names by hand is how
/// the parked file ended up with no reader outside the pair that wrote it.
pub fn vhost_paths(domain: &str) -> (String, String) {
    vhost_paths_for(domain, std::path::Path::new("/etc/nginx/sites-enabled").is_dir())
}

/// Where a freshly rendered vhost for `domain` must be written on this box.
pub fn vhost_target(domain: &str) -> VhostTarget {
    let (in_service, parked) = vhost_paths(domain);
    vhost_target_between(&in_service, &parked)
}

/// Undo a vhost write: put `previous` back if there was one, otherwise remove the
/// file we just created. Returns whether a previous config was restored.
///
/// Every writer that replaces `/etc/nginx/sites-enabled/{domain}.conf` and then
/// validates must funnel its failure path through here. A bare `remove_file` is
/// only correct when the writer knows the path held nothing beforehand — and none
/// of the three writers knew that. `nginx -t` is a whole-server check, so an
/// unrelated broken vhost anywhere on the box fails it, and the site being edited
/// paid for it with its own configuration file.
pub fn restore_or_remove(config_path: &str, previous: Option<&str>) -> bool {
    match previous {
        Some(prev) => {
            // Restore through the same tmp+rename dance the write used, so a crash
            // mid-restore cannot leave a truncated vhost behind.
            let tmp_path = format!("{config_path}.restore");
            let ok = std::fs::write(&tmp_path, prev)
                .and_then(|_| std::fs::rename(&tmp_path, config_path))
                .is_ok();
            if !ok {
                std::fs::remove_file(&tmp_path).ok();
                tracing::error!(
                    "Failed to restore the previous nginx config at {config_path} \
                     ({} bytes) — this domain may now have no vhost",
                    prev.len()
                );
            }
            ok
        }
        None => {
            std::fs::remove_file(config_path).ok();
            false
        }
    }
}

/// Sentence appended to an error so the operator learns whether the previous
/// configuration survived. Saying nothing is what let the old behaviour stay
/// invisible for as long as it did.
pub fn restore_note(restored: bool) -> &'static str {
    if restored {
        " (the previous configuration for this domain was restored)"
    } else {
        ""
    }
}

/// The line that identifies the static branch, in BOTH templates. One constant,
/// because this string being written twice is what produced the v2.68.2 defect
/// below: the decision tested it one way and the insertion another.
const STATIC_INDEX: &str = "index index.html index.htm;";

/// The denies the static branch of both templates carries.
///
/// Each block is paired with the marker that proves it is ALREADY present, so a
/// vhost patched by an earlier version gains only what it lacks instead of a
/// duplicated block. v2.68.0/.1/.2 answered "what population does this fix reach"
/// wrongly three times in a row; this is that question asked of the retrofit's own
/// prior output, which is the one place it had not been asked.
///
/// The rendered layout is not byte-identical to a fresh render and does not need
/// to be: the template emits its denies after `location / { try_files … }` while
/// these land straight after the index line, and regex locations win over prefix
/// locations regardless of order. Order does not change what is served.
const STATIC_DENIES: &[(&str, &str)] = &[
    (
        "location ~ /\\.(?!well-known)",
        "\n\
        \x20   # Retrofitted: a site switched from php to static keeps its application\n\
        \x20   # source in the same docroot. Every deny here exists in the php presets.\n\
        \x20   location ~ /\\.(?!well-known) {\n\
        \x20       deny all;\n\
        \x20   }\n",
    ),
    (
        "location ~ \\.php$",
        "\n\
        \x20   location ~ \\.php$ {\n\
        \x20       deny all;\n\
        \x20   }\n",
    ),
    (
        "location ~ ^/sites/.*/private/",
        "\n\
        \x20   # drupal's private file store: no dot segment and no .php suffix, so\n\
        \x20   # neither deny above covers it.\n\
        \x20   location ~ ^/sites/.*/private/ {\n\
        \x20       deny all;\n\
        \x20   }\n",
    ),
];

/// Decide whether a vhost needs any deny it does not have, and return the patched
/// body if so.
///
/// Pure, so the decision is testable without a box: the caller does the I/O and
/// the `nginx -t` gate. A vhost qualifies when it renders the STATIC branch and
/// carries no FastCGI handler — a php vhost already has these denies inside its
/// preset branch. Returns `None` when nothing is missing, which is what makes the
/// migration idempotent.
///
/// ⚠ The candidacy test and the insertion test must be the SAME test. They were
/// not: candidacy asked `body.contains(STATIC_INDEX)` (a substring, anywhere) and
/// insertion asked `line.trim() == STATIC_INDEX` (a whole line). An index line
/// carrying a trailing comment satisfied the first and never the second, so the
/// file was rewritten with zero denies added — and the caller, which keys its
/// success log on the write rather than on the content, reported that vhost as
/// retrofitted. A false green on an unprotected site, repeating every restart.
pub fn patch_static_vhost(body: &str) -> Option<String> {
    if !body.lines().any(|line| line.trim() == STATIC_INDEX) || body.contains("fastcgi_pass") {
        return None;
    }
    let missing: String = STATIC_DENIES
        .iter()
        .filter(|(marker, _)| !body.contains(marker))
        .map(|(_, block)| *block)
        .collect();
    if missing.is_empty() {
        return None;
    }
    Some(
        body.lines()
            .map(|line| {
                if line.trim() == STATIC_INDEX {
                    format!("{line}\n{missing}")
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Retrofit the static branch's denies onto site vhosts already on disk.
///
/// v2.68.0 fixed the TEMPLATE. A template reaches a site only when something
/// re-renders its vhost, and nothing re-renders on upgrade — so a site already
/// switched from php to static keeps serving `wp-config.php`, `.env` and
/// `.git/config` as plain text after its operator has updated. v2.68.1 put the
/// retrofit in `scripts/update.sh`, and that reaches the PANEL host only: the
/// script's own header records that an agent-only box never runs it (it syncs a
/// git repo, dumps a postgres container, replaces the API — an agent box has
/// none of that), so a fleet member's sites stayed exposed. The agent owns
/// `/etc/nginx/sites-enabled` on every box it runs on, panel and member alike,
/// which makes this the only place the fix reaches the whole population.
///
/// Scoped by what the vhost IS: the static branch's `index index.html
/// index.htm;` and no FastCGI handler. A php vhost already carries these denies
/// inside its preset branch. Idempotent, and it declines to run at all if the
/// server's config is ALREADY failing `nginx -t` — that check is whole-server,
/// so one unrelated broken vhost would otherwise make this revert edits it made
/// correctly and blame itself for a fault it did not cause.
pub async fn retrofit_static_denies() {
    let dir = std::path::Path::new(sites_dir());
    let Ok(entries) = std::fs::read_dir(dir) else { return };

    let mut candidates: Vec<(std::path::PathBuf, String, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("conf") {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("dockpanel-panel.conf") {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(&path) else { continue };
        let Some(patched) = patch_static_vhost(&body) else { continue };
        candidates.push((path, body, patched));
    }

    if candidates.is_empty() {
        return;
    }

    // Refuse to touch anything on a box whose nginx is already unhappy.
    match test_config().await {
        Ok(out) if out.success => {}
        _ => {
            tracing::warn!(
                "Skipping the static-vhost deny retrofit on {} vhost(s): nginx -t already fails, \
                 so a post-edit check could not tell my change from the existing fault",
                candidates.len()
            );
            return;
        }
    }

    let mut written: Vec<(std::path::PathBuf, String)> = Vec::new();
    for (path, previous, patched) in &candidates {
        let tmp = path.with_extension("conf.retrofit");
        if std::fs::write(&tmp, patched)
            .and_then(|_| std::fs::rename(&tmp, path))
            .is_ok()
        {
            written.push((path.clone(), previous.clone()));
        } else {
            std::fs::remove_file(&tmp).ok();
            tracing::warn!("Could not retrofit denies onto {}", path.display());
        }
    }
    if written.is_empty() {
        return;
    }

    match test_config().await {
        Ok(out) if out.success => {
            let names: Vec<String> = written
                .iter()
                .map(|(p, _)| p.file_name().unwrap_or_default().to_string_lossy().to_string())
                .collect();
            tracing::info!(
                "Retrofitted dotfile/.php denies onto {} static vhost(s): {}",
                written.len(),
                names.join(", ")
            );
            reload().await.ok();
        }
        _ => {
            for (path, previous) in &written {
                restore_or_remove(&path.to_string_lossy(), Some(previous));
            }
            tracing::error!(
                "nginx -t rejected the static-vhost deny retrofit — all {} file(s) reverted, \
                 sites untouched",
                written.len()
            );
        }
    }
}

/// Detect the server's primary (non-loopback, non-docker) interface IP for nginx listen directives.
/// Returns empty string if detection fails (templates fall back to wildcard listen).
pub fn detect_bind_ip() -> String {
    use std::net::UdpSocket;
    // Connect to a public IP (doesn't actually send data) to find the outbound interface
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:53").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if ip != "127.0.0.1" {
                    return ip;
                }
            }
        }
    }
    String::new()
}

/// Shared global Nginx map directives written once to `/etc/nginx/conf.d/dockpanel-maps.conf`
/// so multiple proxy/HTTPS vhosts never collide on `duplicate "connection_upgrade" variable`.
pub const DOCKPANEL_MAPS_CONF: &str = "\
# Managed by DockPanel — shared global map definitions
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}
";

/// Ensures `/etc/nginx/conf.d/dockpanel-maps.conf` exists and is up-to-date when nginx conf.d is present.
pub fn ensure_dockpanel_maps_conf() {
    let conf_dir = std::path::Path::new("/etc/nginx/conf.d");
    if !conf_dir.is_dir() {
        return;
    }
    let path = conf_dir.join("dockpanel-maps.conf");
    let unchanged = std::fs::read_to_string(&path)
        .map(|s| s == DOCKPANEL_MAPS_CONF)
        .unwrap_or(false);
    if !unchanged {
        if let Err(e) = std::fs::write(&path, DOCKPANEL_MAPS_CONF) {
            tracing::warn!("Failed writing {}: {e}", path.display());
        }
    }
}

/// Converts a domain into a safe Nginx zone/variable slug (alphanumeric + `_`).
pub fn domain_slug_for(domain: &str) -> String {
    domain
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Initialize Tera templates with embedded unified nginx vhost + partials.
pub fn init_templates() -> Arc<Tera> {
    let mut tera = Tera::default();

    tera.add_raw_templates(vec![
        ("_zones.conf", include_str!("../templates/nginx/_zones.conf")),
        ("_bot_protection.conf", include_str!("../templates/nginx/_bot_protection.conf")),
        ("_security_headers.conf", include_str!("../templates/nginx/_security_headers.conf")),
        ("_runtime_static.conf", include_str!("../templates/nginx/_runtime_static.conf")),
        ("_runtime_php.conf", include_str!("../templates/nginx/_runtime_php.conf")),
        ("_runtime_proxy.conf", include_str!("../templates/nginx/_runtime_proxy.conf")),
        ("vhost.conf", include_str!("../templates/nginx/vhost.conf")),
    ])
    .expect("Failed to load embedded nginx Tera templates");

    Arc::new(tera)
}

/// Validate a filesystem path value used in nginx config (root, ssl_cert, ssl_key).
fn is_safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains("..")
        && !path.contains('\0')
        && path.starts_with('/')
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/-_.".contains(c))
}

/// Allowed nginx directives that can appear in custom_nginx config.
const ALLOWED_NGINX_DIRECTIVES: &[&str] = &[
    "client_max_body_size",
    "gzip",
    "gzip_types",
    "gzip_min_length",
    "proxy_read_timeout",
    "proxy_connect_timeout",
    "proxy_send_timeout",
    "send_timeout",
    "keepalive_timeout",
    "server_tokens",
    "add_header",
    "expires",
    "tcp_nodelay",
    "tcp_nopush",
    "sendfile",
    "types_hash_max_size",
];

/// Dangerous nginx directive prefixes/keywords (case-insensitive).
const DANGEROUS_DIRECTIVES: &[&str] = &[
    "lua_",
    "perl_",
    "proxy_pass",
    "return",
    "rewrite",
    "access_log",
    "error_log",
    "load_module",
    "include",
    "alias",
];

/// Validate custom nginx directives. Rejects dangerous content and only allows whitelisted directives.
fn validate_custom_nginx(custom: &str) -> Result<(), String> {
    if custom.trim().is_empty() {
        return Ok(());
    }

    // Reject block-escape characters
    if custom.contains('{') || custom.contains('}') {
        return Err("Custom nginx config must not contain '{' or '}' (server block escape)".into());
    }

    for line in custom.lines() {
        let line_trimmed = line.trim();

        // Skip empty lines
        if line_trimmed.is_empty() {
            continue;
        }

        // Reject comment-only lines (comment injection)
        if line_trimmed.starts_with('#') {
            return Err("Custom nginx config must not contain comment lines starting with '#'".into());
        }

        // nginx separates statements with ';', so a single LINE can carry many
        // directives. Validating only the first token let an attacker smuggle a
        // dangerous directive past the whitelist, e.g.
        //   "sendfile on; access_log /var/www/victim/public/shell.php;"
        // (leading token 'sendfile' is allowed, the chained access_log was never
        // inspected → cross-tenant log-poisoning file-write/RCE). Split on ';'
        // and validate EVERY statement independently.
        for stmt in line_trimmed.split(';') {
            let trimmed = stmt.trim();

            if trimmed.is_empty() {
                continue;
            }

            // A statement must not start a comment either.
            if trimmed.starts_with('#') {
                return Err("Custom nginx config must not contain comment lines starting with '#'".into());
            }

            // Check for dangerous directives (case-insensitive)
            let lower = trimmed.to_lowercase();
            for dangerous in DANGEROUS_DIRECTIVES {
                if lower.starts_with(dangerous) {
                    return Err(format!(
                        "Custom nginx config contains forbidden directive: {dangerous}"
                    ));
                }
            }

            // Extract the directive name (first word of the statement)
            let directive = trimmed
                .split(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("")
                .to_lowercase();

            if directive.is_empty() {
                continue;
            }

            if !ALLOWED_NGINX_DIRECTIVES.contains(&directive.as_str()) {
                return Err(format!(
                    "Custom nginx directive '{}' is not in the allowed list. Allowed: {}",
                    directive,
                    ALLOWED_NGINX_DIRECTIVES.join(", ")
                ));
            }

            if let Some(reason) = ALREADY_SET_BY_THE_TEMPLATE
                .iter()
                .find(|(name, _)| *name == directive)
                .map(|(_, reason)| *reason)
            {
                return Err(format!(
                    "The site's own configuration already sets '{directive}' — nginx refuses a \
                     duplicate and the whole site would fail to load. {reason}"
                ));
            }
        }
    }

    Ok(())
}

/// Directives the site template already writes at SERVER level, which nginx
/// refuses to see twice in one context.
///
/// The custom block is injected into that same `server { … }`, so accepting one
/// of these produced a configuration nginx rejects — the save came back as a
/// bare `nginx -t` error naming a duplicate the operator could not see, on the
/// most obvious thing anyone types into this box. Worse, a unit test asserted
/// that `client_max_body_size 20m;` was valid input, so the validator was
/// pinned accepting exactly what breaks.
///
/// Derived rather than guessed, and the derivation matters: `add_header` and
/// `gzip_types` are also emitted there and do NOT collide (nginx appends both),
/// and `expires` is emitted only inside `location` blocks, which is a different
/// context. Measured against a real nginx — see the tests below, which assert
/// the whole set both ways.
const ALREADY_SET_BY_THE_TEMPLATE: &[(&str, &str)] = &[
    (
        "client_max_body_size",
        "Change the site's maximum upload size instead — that is the control that writes it.",
    ),
    ("gzip", "Compression is already enabled for every site."),
    (
        "gzip_min_length",
        "Compression is already enabled for every site, with a 256-byte floor.",
    ),
];

/// Defense-in-depth: strip characters that would break out of an
/// `add_header Name "<value>" always;` directive. The backend already rejects
/// these (routes/mod.rs::is_safe_header_value), but the agent renders the value
/// into a root-owned nginx config, so it sanitizes again at this render choke
/// point — any future/legacy caller that forwards an unvalidated CSP /
/// Permissions-Policy value cannot inject nginx directives.
fn sanitize_header_value(v: &str) -> String {
    v.chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\n' | '\r' | '\0' | '{' | '}'))
        .collect()
}

/// Validate a PHP-FPM socket path.
fn is_safe_php_socket(socket: &str) -> bool {
    socket.starts_with("unix:/")
        && socket.ends_with(".sock")
        && !socket.contains("..")
        && !socket.contains('\0')
        && socket[5..] // skip "unix:" prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/-_.".contains(c))
}

/// Resolve the nginx `root` directive path for a static or PHP site.
///
/// When `config_root` is unset or equals the default `/var/www` base, the
/// standard layout `/var/www/{domain}/{sub}` is used (`pub` for PHP Magento,
/// `public` otherwise). When a custom site directory (e.g. `/var/www/old.test`
/// after a rename with `move_directory = false`) or full document root already
/// ending in `/{sub}` is supplied, avoid appending `/{domain}` or duplicating
/// `/{sub}`.
pub fn resolve_nginx_document_root(
    domain: &str,
    runtime: &str,
    config_root: Option<&str>,
    php_preset: Option<&str>,
) -> String {
    let sub = if runtime == "php" && php_preset == Some("magento") {
        "pub"
    } else {
        "public"
    };
    let clean = config_root
        .map(|r| r.trim().trim_end_matches('/'))
        .unwrap_or("");
    if clean.is_empty() || clean == "/var/www" {
        format!("/var/www/{domain}/{sub}")
    } else if clean.ends_with(&format!("/{sub}")) {
        clean.to_string()
    } else {
        format!("{clean}/{sub}")
    }
}

/// Render the appropriate nginx config for a site.
pub fn render_site_config(
    templates: &Tera,
    domain: &str,
    config: &SiteConfig,
) -> Result<String, tera::Error> {
    // Validate fields that get inserted into nginx config
    if let Some(ref root) = config.root {
        if !is_safe_path(root) {
            return Err(tera::Error::msg("Invalid root path"));
        }
    }
    if let Some(ref socket) = config.php_socket {
        if !is_safe_php_socket(socket) {
            return Err(tera::Error::msg("Invalid PHP socket path"));
        }
    }
    if let Some(ref cert) = config.ssl_cert {
        if !is_safe_path(cert) {
            return Err(tera::Error::msg("Invalid SSL certificate path"));
        }
    }
    if let Some(ref key) = config.ssl_key {
        if !is_safe_path(key) {
            return Err(tera::Error::msg("Invalid SSL key path"));
        }
    }

    let mut ctx = Context::new();
    let domain_slug = domain_slug_for(domain);
    ctx.insert("domain", domain);
    ctx.insert("domain_slug", &domain_slug);
    let counterpart = if domain.starts_with("www.") {
        Some(domain.trim_start_matches("www.").to_string())
    } else if domain.split('.').count() == 2 {
        Some(format!("www.{domain}"))
    } else {
        None
    };
    ctx.insert("counterpart", &counterpart);
    ctx.insert("root", config.root.as_deref().unwrap_or("/var/www"));
    let document_root = resolve_nginx_document_root(
        domain,
        &config.runtime,
        config.root.as_deref(),
        config.php_preset.as_deref(),
    );
    ctx.insert("document_root", &document_root);
    ctx.insert("bind_ip", &detect_bind_ip());
    ctx.insert("runtime", &config.runtime);

    // Resource limits
    let rate_limit = config.rate_limit.unwrap_or(0);
    ctx.insert("rate_limit", &rate_limit);
    let max_upload_mb = config.max_upload_mb.unwrap_or(64);
    ctx.insert("max_upload_mb", &max_upload_mb);

    // Custom nginx directives — validate before inserting
    if let Some(ref custom) = config.custom_nginx {
        validate_custom_nginx(custom).map_err(tera::Error::msg)?;
    }
    ctx.insert("custom_nginx", &config.custom_nginx.as_deref().unwrap_or(""));

    // FastCGI cache (PHP sites only)
    let fastcgi_cache = config.fastcgi_cache.unwrap_or(false) && config.runtime == "php";
    ctx.insert("fastcgi_cache", &fastcgi_cache);

    // Redis object cache (PHP sites only)
    let redis_cache = config.redis_cache.unwrap_or(false) && config.runtime == "php";
    ctx.insert("redis_cache", &redis_cache);
    ctx.insert("redis_db", &config.redis_db.unwrap_or(0));

    // WAF (ModSecurity)
    let waf_enabled = config.waf_enabled.unwrap_or(false);
    ctx.insert("waf_enabled", &waf_enabled);
    ctx.insert("waf_mode", &config.waf_mode.as_deref().unwrap_or("detection"));

    // CSP and security headers
    // Rendered verbatim into `add_header ... "<value>" always;` — sanitize so a
    // stray `"`/`\`/brace cannot break out of the quoted argument and inject
    // directives (backend also validates via is_safe_header_value).
    let csp_safe = sanitize_header_value(config.csp_policy.as_deref().unwrap_or(""));
    let perms_safe = sanitize_header_value(
        config.permissions_policy.as_deref().unwrap_or("camera=(), microphone=(), geolocation=()"),
    );
    ctx.insert("csp_policy", &csp_safe);
    ctx.insert("permissions_policy", &perms_safe);

    // Bot protection
    ctx.insert("bot_protection", &config.bot_protection.as_deref().unwrap_or("off"));

    let cert_path = format!("/etc/dockpanel/ssl/{domain}/fullchain.pem");
    let key_path = format!("/etc/dockpanel/ssl/{domain}/privkey.pem");
    let certs_exist = std::path::Path::new(&cert_path).exists() && std::path::Path::new(&key_path).exists();

    // If ssl option is omitted (None), preserve SSL if valid certificates exist on disk
    let ssl = config.ssl.unwrap_or(certs_exist);
    ctx.insert("ssl", &ssl);

    if ssl {
        ctx.insert(
            "ssl_cert",
            config
                .ssl_cert
                .as_deref()
                .unwrap_or(&cert_path),
        );
        ctx.insert(
            "ssl_key",
            config
                .ssl_key
                .as_deref()
                .unwrap_or(&key_path),
        );
    }

    ensure_dockpanel_maps_conf();

    match config.runtime.as_str() {
        "proxy" | "node" | "python" => {
            ctx.insert("proxy_port", &config.proxy_port.unwrap_or(3000));
            ctx.insert("runtime", &"proxy");
        }
        "php" => {
            ctx.insert(
                "php_socket",
                config
                    .php_socket
                    .as_deref()
                    .unwrap_or("unix:/run/php/php-fpm.sock"),
            );
            ctx.insert("php_preset", &config.php_preset.as_deref().unwrap_or("generic"));
        }
        _ => {
            ctx.insert("runtime", &"static");
        }
    }

    templates.render("vhost.conf", &ctx)
}

/// Write a per-site PHP-FPM pool config with resource limits.
///
/// Debian-shaped layout only (`/etc/php/{version}/fpm/pool.d`) — the RHEL
/// family has no per-version pool directory to write into (one `php-fpm`
/// package serves whichever stream is active), so this never runs there in
/// practice: `nginx.rs::put_site()` only calls it for a socket path that
/// resolved to the Debian shape in the first place. If that ever changes,
/// this early return keeps a RHEL call a no-op (degrading to the shared
/// pool) rather than an error.
pub fn write_php_pool_config(
    domain: &str,
    php_version: &str,
    memory_mb: u32,
    max_workers: u32,
    max_upload_mb: u32,
    pool_owner: Option<(&str, &str)>,
) -> Result<(), String> {
    let pool_dir = format!("/etc/php/{php_version}/fpm/pool.d");
    if !std::path::Path::new(&pool_dir).exists() {
        return Ok(()); // Debian pool.d tree absent (RHEL, or PHP not installed) — skip silently
    }

    // Sanitize domain for use as pool name (replace dots with underscores)
    let pool_name = domain.replace('.', "_");

    // SFTP-enabled sites own their content under their own uid/gid (see
    // `services::sftp_accounts`), so the pool that reads/writes it must run as
    // that same identity — `www-data` would lose write access the moment the
    // site's directory is re-chowned. `None` (every non-SFTP site, the common
    // case) keeps the original shared identity.
    let (user, group) = pool_owner.unwrap_or(("www-data", "www-data"));

    let upload_mb = max_upload_mb.clamp(1, 10240);
    // Allow a small margin for multipart form headers above upload_max_filesize.
    let post_max_mb = upload_mb.saturating_add(4);

    let config = format!(
        r#"[{pool_name}]
user = {user}
group = {group}
listen = /run/php/php{php_version}-fpm-{pool_name}.sock
listen.owner = {user}
listen.group = {group}
listen.mode = 0660

pm = dynamic
pm.max_children = {max_workers}
pm.start_servers = {start}
pm.min_spare_servers = 1
pm.max_spare_servers = {spare}
pm.max_requests = 500

php_admin_value[memory_limit] = {memory_mb}M
php_admin_value[upload_max_filesize] = {upload_mb}M
php_admin_value[post_max_size] = {post_max_mb}M
php_admin_value[max_execution_time] = 300
"#,
        start = std::cmp::min(2, max_workers),
        spare = std::cmp::min(3, max_workers),
    );

    let pool_path = format!("{pool_dir}/{pool_name}.conf");
    std::fs::write(&pool_path, &config)
        .map_err(|e| format!("Failed to write FPM pool config: {e}"))?;

    tracing::info!(
        "PHP-FPM pool config written: {pool_path} (user={user}, workers={max_workers}, memory={memory_mb}M, upload={upload_mb}M)"
    );
    Ok(())
}

/// Remove orphaned per-site PHP-FPM pool configs for `domain` across every PHP
/// version other than `keep_version` (pass `None` on runtime switch away from
/// PHP or on site delete). Returns the list of PHP versions whose pools were
/// removed so the caller can reload their FPM units.
pub fn cleanup_orphaned_php_pools(domain: &str, keep_version: Option<&str>) -> Vec<String> {
    let pool_name = domain.replace('.', "_");
    let mut removed_versions = Vec::new();
    for version in &["8.1", "8.2", "8.3", "8.4", "8.5"] {
        if keep_version == Some(*version) {
            continue;
        }
        let pool_path = format!("/etc/php/{version}/fpm/pool.d/{pool_name}.conf");
        if std::path::Path::new(&pool_path).exists() {
            if let Err(e) = std::fs::remove_file(&pool_path) {
                tracing::warn!("Failed to remove orphaned PHP pool {pool_path}: {e}");
            } else {
                tracing::info!("Removed orphaned PHP pool: {pool_path}");
                removed_versions.push((*version).to_string());
            }
        }
    }
    removed_versions
}

/// Rewrite every `server_name ...;` directive in an nginx config by adding
/// `alias` (if not already present). Returns `(updated_content, matched_any)`.
pub fn rewrite_server_name_add(content: &str, alias: &str) -> (String, bool) {
    let mut matched = false;
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("server_name ") && trimmed.ends_with(';') {
            matched = true;
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            let names_part = trimmed
                .strip_prefix("server_name ")
                .unwrap_or("")
                .trim_end_matches(';')
                .trim();
            let mut tokens: Vec<&str> = names_part.split_whitespace().collect();
            if !tokens.contains(&alias) {
                tokens.push(alias);
            }
            out.push(format!("{indent}server_name {};", tokens.join(" ")));
        } else {
            out.push(line.to_string());
        }
    }
    let mut result = out.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    (result, matched)
}

/// Rewrite every `server_name ...;` directive in an nginx config by removing
/// exact token `alias` (never removing the primary `domain`).
pub fn rewrite_server_name_remove(content: &str, domain: &str, alias: &str) -> String {
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("server_name ") && trimmed.ends_with(';') {
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            let names_part = trimmed
                .strip_prefix("server_name ")
                .unwrap_or("")
                .trim_end_matches(';')
                .trim();
            let tokens: Vec<&str> = names_part
                .split_whitespace()
                .filter(|t| *t != alias || *t == domain)
                .collect();
            out.push(format!("{indent}server_name {};", tokens.join(" ")));
        } else {
            out.push(line.to_string());
        }
    }
    let mut result = out.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Extract non-primary domain aliases currently listed on `server_name` lines.
pub fn extract_server_name_aliases(content: &str, domain: &str) -> Vec<String> {
    let mut aliases = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("server_name ") && trimmed.ends_with(';') {
            let names_part = trimmed
                .strip_prefix("server_name ")
                .unwrap_or("")
                .trim_end_matches(';')
                .trim();
            for name in names_part.split_whitespace() {
                if name != domain && !aliases.iter().any(|a| a == name) {
                    aliases.push(name.to_string());
                }
            }
        }
    }
    aliases
}

/// Re-apply site overlays (domain aliases, redirects include, password-protect
/// include) onto a freshly rendered vhost so toggling SSL, PHP version, WAF, or
/// limits never silently drops them.
pub fn apply_vhost_overlays(domain: &str, rendered: &str, existing_conf: Option<&str>) -> String {
    let mut result = rendered.to_string();

    // 1. Carry over any extra server_name aliases from the prior vhost config.
    if let Some(prev) = existing_conf {
        for alias in extract_server_name_aliases(prev, domain) {
            let (updated, _) = rewrite_server_name_add(&result, &alias);
            result = updated;
        }
    }

    // 2. Re-attach active redirects / password-protection include directives if
    //    their backing config files exist and are non-empty.
    let redirects_file = format!("/etc/nginx/redirects/{domain}.conf");
    let auth_file = format!("/etc/nginx/auth/{domain}.conf");
    let wp_harden_file = format!("/etc/nginx/wp-hardening/{domain}.conf");
    let mut extra_includes = String::new();

    if let Ok(c) = std::fs::read_to_string(&redirects_file) {
        if !c.trim().is_empty() && !result.contains(&format!("include {redirects_file};")) {
            extra_includes.push_str(&format!("    include {redirects_file};\n"));
        }
    }
    if let Ok(c) = std::fs::read_to_string(&auth_file) {
        if !c.trim().is_empty() && !result.contains(&format!("include {auth_file};")) {
            extra_includes.push_str(&format!("    include {auth_file};\n"));
        }
    }
    if let Ok(c) = std::fs::read_to_string(&wp_harden_file) {
        if !c.trim().is_empty() && !result.contains(&format!("include {wp_harden_file};")) {
            extra_includes.push_str(&format!("    include {wp_harden_file};\n"));
        }
    }

    if !extra_includes.is_empty() {
        if let Some(pos) = result.rfind('}') {
            result = format!("{}{}{}", &result[..pos], extra_includes, &result[pos..]);
        }
    }

    result
}

/// Discover installed PHP-FPM version directory names under `/etc/php` (e.g. `"8.3"`, `"8.4"`).
pub fn installed_php_fpm_versions() -> Vec<String> {
    let mut versions = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/etc/php") {
        for entry in entries.flatten() {
            if !entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if std::path::Path::new(&format!("/etc/php/{name}/fpm/pool.d")).is_dir() {
                versions.push(name);
            }
        }
    }
    versions.sort();
    versions
}

/// Return the automatic `www.` / apex counterpart domain used by `vhost.conf` for `domain`.
pub fn counterpart_domain(domain: &str) -> Option<String> {
    if let Some(apex) = domain.strip_prefix("www.") {
        Some(apex.to_string())
    } else if domain.split('.').count() == 2 {
        Some(format!("www.{domain}"))
    } else {
        None
    }
}

/// Extract custom `server_name` aliases from an existing vhost, excluding `domain` and its automatic counterpart.
pub fn extract_custom_aliases(conf_content: &str, domain: &str) -> Vec<String> {
    let counterpart = counterpart_domain(domain);
    extract_server_name_aliases(conf_content, domain)
        .into_iter()
        .filter(|alias| counterpart.as_deref() != Some(alias.as_str()))
        .collect()
}

fn vhost_serves_domain(content: &str, target: &str) -> bool {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("server_name ") && trimmed.ends_with(';') {
            let names = trimmed
                .strip_prefix("server_name ")
                .unwrap_or("")
                .trim_end_matches(';')
                .trim();
            if names
                .split_whitespace()
                .any(|tok| tok.eq_ignore_ascii_case(target))
            {
                return true;
            }
        }
    }
    false
}

/// Scan vhost configs in `sites_dir` (and `parked_dir` when separate) for any other site serving `new_domain` as a `server_name` alias.
pub fn find_vhost_alias_conflict(new_domain: &str, old_domain: &str) -> Option<String> {
    let skip_live = format!("{old_domain}.conf");
    let skip_parked = format!("{old_domain}.conf.disabled");
    let live_dir = sites_dir();
    let parked = parked_dir();

    if let Ok(entries) = std::fs::read_dir(live_dir) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if !fname.ends_with(".conf")
                || fname == skip_live
                || fname == "dockpanel-panel.conf"
            {
                continue;
            }
            if let Ok(content) = std::fs::read_to_string(entry.path()) {
                if vhost_serves_domain(&content, new_domain) {
                    return Some(entry.path().display().to_string());
                }
            }
        }
    }

    if parked != live_dir {
        if let Ok(entries) = std::fs::read_dir(parked) {
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname == skip_parked || !fname.ends_with(".conf.disabled") {
                    continue;
                }
                if let Ok(content) = std::fs::read_to_string(entry.path()) {
                    if vhost_serves_domain(&content, new_domain) {
                        return Some(entry.path().display().to_string());
                    }
                }
            }
        }
    }

    None
}

/// Render a lightweight HTTP 301 redirect vhost for `old_domain` pointing to `new_domain`.
pub fn render_old_domain_redirect_stub(old_domain: &str, new_domain: &str, use_https: bool) -> String {
    let bind_ip = detect_bind_ip();
    let listen_v4 = if bind_ip.is_empty() {
        "    listen 80;".to_string()
    } else {
        format!("    listen {bind_ip}:80;")
    };
    let server_names = match counterpart_domain(old_domain) {
        Some(cp) => format!("{old_domain} {cp}"),
        None => old_domain.to_string(),
    };
    let scheme = if use_https { "https" } else { "http" };
    format!(
        "# Temporary redirect created by DockPanel domain rename ({old_domain} -> {new_domain})\n\
         server {{\n\
         {listen_v4}\n\
             listen [::]:80;\n\
             server_name {server_names};\n\
         \n\
             location /.well-known/acme-challenge/ {{\n\
                 root /var/www/acme;\n\
             }}\n\
         \n\
             location / {{\n\
                 return 301 {scheme}://{new_domain}$request_uri;\n\
             }}\n\
         }}\n"
    )
}

/// Reload PHP-FPM for a given version (resolves Debian `php{v}-fpm` vs RHEL `php-fpm`).
pub async fn reload_php_fpm(php_version: &str) -> Result<(), String> {
    let service = crate::services::pkg::service_name(&format!("php{php_version}-fpm")).await;
    let output = safe_command("systemctl")
        .args(["reload", &service])
        .output()
        .await
        .map_err(|e| format!("Failed to reload {service}: {e}"))?;

    if output.status.success() {
        tracing::info!("{service} reloaded");
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        tracing::warn!("{service} reload failed: {stderr}");
        Err(format!("{service} reload failed: {stderr}"))
    }
}

/// Run `nginx -t` to test configuration.
pub async fn test_config() -> Result<CmdOutput, std::io::Error> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        safe_command("nginx").arg("-t").output(),
    )
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "nginx -t timed out"))??;

    Ok(CmdOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

/// Reload nginx gracefully.
pub async fn reload() -> Result<(), String> {
    // Try systemctl reload nginx first (recycles workers cleanly under systemd)
    if let Ok(out) = safe_command("systemctl").args(["reload", "nginx"]).output().await {
        if out.status.success() {
            tracing::info!("Nginx reloaded successfully via systemctl");
            return Ok(());
        }
    }

    let output = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        safe_command("nginx").args(["-s", "reload"]).output(),
    )
    .await
    .map_err(|_| "Nginx reload timed out".to_string())?
    .map_err(|e| format!("Failed to execute nginx: {e}"))?;

    if output.status.success() {
        tracing::info!("Nginx reloaded successfully");
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::error!("Nginx reload failed: {stderr}");
        Err(format!("Nginx reload failed: {stderr}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── where a rendered vhost lands — s317 / v2.74.0 ───────────────────
    //
    // These exercise the DECISION, not the two names it chooses between. It was
    // extracted precisely so it could be reached from here: while it lived
    // inline in five writers there was nothing a test could hold.

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("dockpanel-vhost-target-{name}"));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn a_site_with_nothing_parked_is_written_into_service() {
        let dir = scratch("live");
        let in_service = dir.join("a.example.conf");
        let parked = dir.join("a.example.conf.disabled");
        std::fs::write(&in_service, "server {}").unwrap();

        let target = vhost_target_between(in_service.to_str().unwrap(), parked.to_str().unwrap());

        assert_eq!(target.path(), in_service.to_str().unwrap());
        assert!(target.is_live(), "a live site still owes nginx a test and a reload");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_parked_body_takes_the_write_and_the_site_stays_offline() {
        let dir = scratch("parked");
        let in_service = dir.join("b.example.conf");
        let parked = dir.join("b.example.conf.disabled");
        std::fs::write(&in_service, "return 503;").unwrap();
        std::fs::write(&parked, "server { listen 80; }").unwrap();

        let target = vhost_target_between(in_service.to_str().unwrap(), parked.to_str().unwrap());

        // The invariant the whole fix exists for: the render does not replace
        // whatever is answering for this name.
        assert_ne!(target.path(), in_service.to_str().unwrap());
        assert_eq!(target.path(), parked.to_str().unwrap());
        assert!(
            !target.is_live(),
            "nothing went into service, so no reload is owed and none may be claimed"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_stub_is_left_alone_even_when_the_parked_body_is_empty() {
        // An empty file is still a parked body. Keying on content rather than
        // existence would have made a truncated backup look like a live site.
        let dir = scratch("empty");
        let in_service = dir.join("d.example.conf");
        let parked = dir.join("d.example.conf.disabled");
        std::fs::write(&in_service, "return 503;").unwrap();
        std::fs::write(&parked, "").unwrap();

        let target = vhost_target_between(in_service.to_str().unwrap(), parked.to_str().unwrap());

        assert!(!target.is_live());
        assert_eq!(target.path(), parked.to_str().unwrap());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_maintenance_response_answers_where_the_site_answered() {
        // The exact shape the templates emit when the panel knows its address.
        // A stub naming `listen 80` is attached to a different socket and is
        // never consulted, which is how disabling a site did nothing at all.
        let vhost = "server {\n    listen 203.0.113.10:80;\n    listen [::]:80;\n    server_name a.example;\n    root /var/www/a.example/public;\n}\n";
        let l = listener_lines(vhost);
        assert!(l.contains("listen 203.0.113.10:80;"), "the site's own address must come across: {l}");
        assert!(l.contains("listen [::]:80;"));
        assert!(!l.contains("server_name"), "only listeners and certificates travel");
        assert!(!l.contains("root "));
    }

    #[test]
    fn a_tls_site_can_still_say_it_is_disabled_over_https() {
        // `listen …443 ssl` without a certificate is a config nginx refuses, so
        // the certificate lines have to travel with the listener.
        let vhost = "server {\n    listen 203.0.113.10:80;\n    server_name a.example;\n}\nserver {\n    listen 203.0.113.10:443 ssl;\n    listen [::]:443 ssl;\n    ssl_certificate /etc/ssl/a/fullchain.pem;\n    ssl_certificate_key /etc/ssl/a/privkey.pem;\n    ssl_protocols TLSv1.2 TLSv1.3;\n}\n";
        let l = listener_lines(vhost);
        assert!(l.contains("listen 203.0.113.10:443 ssl;"));
        assert!(l.contains("ssl_certificate /etc/ssl/a/fullchain.pem;"));
        assert!(l.contains("ssl_certificate_key /etc/ssl/a/privkey.pem;"));
        // Everything else about TLS has a working default; carrying it would be
        // copying the site rather than its doorway.
        assert!(!l.contains("ssl_protocols"));
    }

    #[test]
    fn a_repeated_listener_is_emitted_once() {
        // Both server blocks of the https template carry `listen [::]:80`, and
        // nginx refuses a server block that names the same address twice.
        let vhost = "server {\n    listen [::]:80;\n}\nserver {\n    listen [::]:80;\n}\n";
        assert_eq!(listener_lines(vhost).matches("listen [::]:80;").count(), 1);
    }

    #[test]
    fn both_paths_come_from_one_function_so_they_cannot_drift() {
        // The writer that parks a body and every writer that has to notice it
        // read the same two names from here.
        let (in_service, parked) = vhost_paths_for("c.example", true);
        assert!(in_service.ends_with("/sites-enabled/c.example.conf"));
        assert!(parked.ends_with("/sites-available/c.example.conf.disabled"));
        assert_ne!(in_service, parked);
    }

    #[test]
    fn the_rhel_family_has_no_second_directory_so_both_paths_share_conf_d() {
        // RHEL's nginx package ships neither sites-available nor sites-enabled;
        // this is the branch that was missing entirely, and every site write on
        // that family failed ENOENT until it existed.
        let (in_service, parked) = vhost_paths_for("c.example", false);
        assert_eq!(in_service, "/etc/nginx/conf.d/c.example.conf");
        assert_eq!(parked, "/etc/nginx/conf.d/c.example.conf.disabled");
        assert_ne!(in_service, parked);
        // nginx's own `include conf.d/*.conf` cannot match the parked name.
        assert!(!parked.ends_with(".conf"), "the parked name must fall outside nginx's own glob");
    }

    // ── static-vhost deny retrofit — s311 / v2.68.2 ─────────────────────
    //
    // The defect these guard against is not "the denies are missing from the
    // template" (v2.68.0 fixed that and a pin suite covers it). It is that a
    // template fix does not reach a vhost already written, and the site that
    // most needs it — one switched from php to static — is exactly a vhost
    // already written.

    const STATIC_VHOST: &str = "server {\n    listen 80;\n    server_name a.example;\n    root /var/www/a.example/public;\n    index index.html index.htm;\n\n    location / {\n        try_files $uri $uri/ =404;\n    }\n}\n";

    #[test]
    fn retrofit_patches_a_static_vhost_once_and_only_once() {
        let patched = patch_static_vhost(STATIC_VHOST).expect("a static vhost is a candidate");
        assert!(patched.contains("location ~ /\\.(?!well-known)"));
        assert!(patched.contains("location ~ \\.php$"));
        assert!(patched.contains("location ~ ^/sites/.*/private/"));
        // The site must keep working: the original serving block survives.
        assert!(patched.contains("try_files $uri $uri/ =404;"));
        assert!(patched.contains("root /var/www/a.example/public;"));
        // Idempotent — a second pass is not a candidate at all.
        assert!(patch_static_vhost(&patched).is_none());
        // Exactly one insertion, not one per line.
        assert_eq!(patched.matches("deny all;").count(), 3);
    }

    #[test]
    fn retrofit_adds_only_the_deny_an_earlier_version_missed() {
        // The reach question asked of this function's OWN prior output. A box
        // patched by v2.68.2 carries two denies; v2.68.3 adds a third. It must
        // gain exactly that one and duplicate neither of the others — the shape
        // that made a template fix, then a panel-only fix, each reach the wrong
        // population.
        let v2682 = patch_static_vhost(STATIC_VHOST).expect("candidate");
        let stale = v2682.replace(
            "\n    # drupal's private file store: no dot segment and no .php suffix, so\n    # neither deny above covers it.\n    location ~ ^/sites/.*/private/ {\n        deny all;\n    }\n",
            "",
        );
        assert!(!stale.contains("sites/.*/private"), "fixture must model a v2.68.2 body");
        assert_eq!(stale.matches("deny all;").count(), 2);

        let upgraded = patch_static_vhost(&stale).expect("a two-deny body is still a candidate");
        assert_eq!(upgraded.matches("deny all;").count(), 3);
        assert_eq!(upgraded.matches("location ~ /\\.(?!well-known)").count(), 1);
        assert_eq!(upgraded.matches("location ~ \\.php$").count(), 1);
        assert_eq!(upgraded.matches("location ~ ^/sites/.*/private/").count(), 1);
        assert!(patch_static_vhost(&upgraded).is_none());
    }

    #[test]
    fn retrofit_never_returns_a_body_it_added_nothing_to() {
        // The caller logs "Retrofitted … onto <file>" on any successful WRITE, not
        // on content. So a Some(_) carrying zero denies is a false green on an
        // unprotected vhost, repeating every restart. It happened: candidacy asked
        // `contains(index…)` (substring) and insertion asked `trim() ==` (whole
        // line), and a trailing comment satisfied one and never the other.
        let commented = STATIC_VHOST.replace(
            "    index index.html index.htm;\n",
            "    index index.html index.htm; # set by hand\n",
        );
        assert!(commented.contains("index index.html index.htm;"), "substring still present");
        assert!(
            !commented.lines().any(|l| l.trim() == "index index.html index.htm;"),
            "…but no whole line matches — the two predicates disagree on this input",
        );

        // Whatever the verdict, it may never be "changed, with nothing added".
        for body in [&commented, &STATIC_VHOST.to_string()] {
            if let Some(out) = patch_static_vhost(body) {
                assert!(
                    out.contains("deny all;"),
                    "returned a patched body with no deny in it",
                );
            }
        }
    }

    #[test]
    fn retrofit_skips_a_php_vhost() {
        // A php vhost carries the denies in its preset branch already, and its
        // `.php` location is a HANDLER — denying it would stop the site dead.
        let php = "server {\n    index index.html index.htm;\n    location ~ \\.php$ {\n        fastcgi_pass unix:/run/php/php8.3-fpm.sock;\n    }\n}\n";
        assert!(patch_static_vhost(php).is_none());
    }

    #[test]
    fn retrofit_skips_a_vhost_that_is_not_static() {
        // A proxy vhost has no static index line; nothing to key on, nothing to do.
        let proxy = "server {\n    location / {\n        proxy_pass http://127.0.0.1:3000;\n    }\n}\n";
        assert!(patch_static_vhost(proxy).is_none());
    }

    // ── custom_nginx per-statement validation — s241 C2 ─────────────────

    #[test]
    fn custom_nginx_blocks_semicolon_chained_directive() {
        // The whole-line-token bypass: a whitelisted leading directive must not
        // let a dangerous directive ride along after ';'.
        assert!(validate_custom_nginx("sendfile on; access_log /var/www/victim/public/shell.php;").is_err());
        assert!(validate_custom_nginx("gzip on; return 301 https://evil$request_uri;").is_err());
        assert!(validate_custom_nginx("add_header X y; proxy_pass http://169.254.169.254/;").is_err());
        assert!(validate_custom_nginx("client_max_body_size 10m; error_log /tmp/x;").is_err());
    }

    #[test]
    fn custom_nginx_allows_benign_statements() {
        assert!(validate_custom_nginx("proxy_read_timeout 120s;").is_ok());
        assert!(validate_custom_nginx("gzip_types text/css application/json;").is_ok());
        assert!(validate_custom_nginx("add_header X-Frame-Options SAMEORIGIN;").is_ok());
        assert!(validate_custom_nginx("").is_ok());
        // Block-escape and comment injection still rejected.
        assert!(validate_custom_nginx("location / { root /etc; }").is_err());
        assert!(validate_custom_nginx("# sneaky").is_err());
    }

    /// This test used to assert the OPPOSITE — that `client_max_body_size 20m;`
    /// is valid input — which pinned the validator accepting the single most
    /// obvious thing an operator types here, and nginx then refused the whole
    /// site with `"client_max_body_size" directive is duplicate`. The site
    /// template writes it at server level and the custom block lands in that
    /// same server block.
    #[test]
    fn custom_nginx_refuses_what_the_template_already_sets() {
        for stmt in [
            "client_max_body_size 20m;",
            "gzip on;",
            "gzip_min_length 512;",
            // Case and leading whitespace must not smuggle one past.
            "  Client_Max_Body_Size 50m;",
            // Nor may it ride behind a statement that is fine on its own.
            "proxy_read_timeout 60s; gzip off;",
        ] {
            let e = validate_custom_nginx(stmt).expect_err(stmt);
            assert!(e.contains("already sets"), "{stmt} -> {e}");
        }
    }

    /// The other half, and the reason the list is three names rather than the
    /// six the template emits: these ARE written by the template too, and nginx
    /// accepts them a second time — `add_header` and `gzip_types` append, and
    /// `expires` appears only inside `location` blocks, a different context.
    /// Refusing them would take away working configuration.
    #[test]
    fn custom_nginx_still_allows_what_the_template_emits_without_colliding() {
        assert!(validate_custom_nginx("add_header X-Extra 1;").is_ok());
        assert!(validate_custom_nginx("gzip_types application/wasm;").is_ok());
        assert!(validate_custom_nginx("expires 1d;").is_ok());
    }

    // ── header-value sanitization — s241 C1 (agent defense-in-depth) ────

    #[test]
    fn header_sanitize_strips_breakout_chars() {
        assert_eq!(sanitize_header_value("default-src 'self'; script-src 'self'"), "default-src 'self'; script-src 'self'");
        // Quote / backslash / braces removed so they can't close the add_header arg.
        assert_eq!(sanitize_header_value("x\" always; location /p { }"), "x always; location /p  ");
        assert!(!sanitize_header_value("a\"b\\c{d}").contains('"'));
        assert!(!sanitize_header_value("a\"b\\c{d}").contains('\\'));
    }

    #[test]
    fn unified_vhost_templates_fix_bad_bot_symfony_hsts_and_proxy_drift() {
        let templates = init_templates();
        let make_cfg = |runtime: &str, preset: Option<&str>, ssl: bool, waf: bool, bot: &str| SiteConfig {
            runtime: runtime.to_string(),
            root: None,
            proxy_port: Some(3000),
            php_socket: Some("unix:/run/php/php8.3-fpm.sock".to_string()),
            ssl: Some(ssl),
            ssl_cert: Some("/etc/dockpanel/ssl/app.example.com/fullchain.pem".to_string()),
            ssl_key: Some("/etc/dockpanel/ssl/app.example.com/privkey.pem".to_string()),
            rate_limit: Some(20),
            max_upload_mb: Some(64),
            php_memory_mb: None,
            php_max_workers: None,
            custom_nginx: None,
            php_preset: preset.map(String::from),
            app_command: None,
            fastcgi_cache: Some(false),
            redis_cache: Some(false),
            redis_db: None,
            waf_enabled: Some(waf),
            waf_mode: None,
            csp_policy: Some("default-src 'self'".to_string()),
            permissions_policy: None,
            bot_protection: Some(bot.to_string()),
            pool_user: None,
            pool_group: None,
        };

        // 1. Domain-scoped $bad_bot_<slug> prevents duplicate variable collision across vhosts
        let wp = render_site_config(&templates, "my-shop.example.com", &make_cfg("php", Some("wordpress"), true, true, "block")).unwrap();
        assert!(wp.contains("map $http_user_agent $bad_bot_my_shop_example_com"));
        assert!(wp.contains("if ($bad_bot_my_shop_example_com) { return 403; }"));
        // HSTS & CSP preserved inside static asset location block AND server block (>= 2 occurrences)
        assert!(wp.matches("Strict-Transport-Security").count() >= 2);
        assert!(wp.matches("Content-Security-Policy").count() >= 2);
        // Shared connection_upgrade map must NOT be duplicated in individual vhosts
        assert!(!wp.contains("map $http_upgrade $connection_upgrade"));

        // 2. Symfony denies all dotfiles except .well-known
        let sym = render_site_config(&templates, "sym.example.com", &make_cfg("php", Some("symfony"), false, false, "off")).unwrap();
        assert!(sym.contains("location ~ /\\.(?!well-known)"));
        assert!(!sym.contains("location ~ /\\.(env|git)"));

        // 3. Proxy HTTP inherits WAF and gzip parity
        let proxy = render_site_config(&templates, "api.example.com", &make_cfg("proxy", None, false, true, "off")).unwrap();
        assert!(proxy.contains("modsecurity on;"));
        assert!(proxy.contains("gzip on;"));
        assert!(proxy.contains("proxy_pass http://127.0.0.1:3000;"));
    }

    #[test]
    fn resolve_and_render_document_root_avoids_double_append() {
        assert_eq!(
            resolve_nginx_document_root("new.example.com", "php", None, Some("wordpress")),
            "/var/www/new.example.com/public"
        );
        assert_eq!(
            resolve_nginx_document_root("new.example.com", "php", Some("/var/www/"), None),
            "/var/www/new.example.com/public"
        );
        assert_eq!(
            resolve_nginx_document_root("new.example.com", "php", Some("/var/www/old.example.com"), Some("wordpress")),
            "/var/www/old.example.com/public"
        );
        assert_eq!(
            resolve_nginx_document_root("new.example.com", "php", Some("/var/www/old.example.com/public"), Some("wordpress")),
            "/var/www/old.example.com/public"
        );
        assert_eq!(
            resolve_nginx_document_root("new.example.com", "php", Some("/var/www/old.example.com"), Some("magento")),
            "/var/www/old.example.com/pub"
        );
        assert_eq!(
            resolve_nginx_document_root("new.example.com", "php", Some("/var/www/old.example.com/pub"), Some("magento")),
            "/var/www/old.example.com/pub"
        );
        assert_eq!(
            resolve_nginx_document_root("new.example.com", "static", Some("/var/www/old.example.com"), Some("magento")),
            "/var/www/old.example.com/public"
        );

        let templates = init_templates();
        let cfg = SiteConfig {
            runtime: "php".to_string(),
            root: Some("/var/www/old.example.com".to_string()),
            proxy_port: None,
            php_socket: Some("unix:/run/php/php8.3-fpm.sock".to_string()),
            ssl: Some(false),
            ssl_cert: None,
            ssl_key: None,
            rate_limit: None,
            max_upload_mb: Some(64),
            php_memory_mb: None,
            php_max_workers: None,
            custom_nginx: None,
            php_preset: Some("wordpress".to_string()),
            app_command: None,
            fastcgi_cache: Some(false),
            redis_cache: Some(false),
            redis_db: None,
            waf_enabled: Some(false),
            waf_mode: None,
            csp_policy: None,
            permissions_policy: None,
            bot_protection: Some("off".to_string()),
            pool_user: None,
            pool_group: None,
        };
        let rendered = render_site_config(&templates, "new.example.com", &cfg).unwrap();
        assert!(rendered.contains("root /var/www/old.example.com/public;"));
        assert!(!rendered.contains("old.example.com/new.example.com"));
        assert!(!rendered.contains("old.example.com/public/public"));
    }
}
