# Installing Dartpijl in a Debian 12 LXC

Target: Proxmox VE, unprivileged Debian 12 LXC (1 vCPU, 512 MB RAM, 4 GB disk).
Participants come in through the reverse proxy (Pangolin or Caddy) over HTTPS;
the admin area is only reachable over Tailscale.

```
 participants ──internet──► Pangolin (VPS: domain, TLS) ──tunnel──► Newt (in the LXC)
                                                                     │
                                                                     ▼
                                                    127.0.0.1:8080  dartpijl serve  (public; /admin → 404)
                                                                     │
 admin (phone/laptop) ──tailnet──► tailscale serve :443 (HTTPS) ──► 127.0.0.1:8081  (admin listener)
                                                                     │
                                                     /var/lib/dartpijl/dartpijl.db
     every hour   dartpijl ──VACUUM INTO──► /var/lib/dartpijl/backup/dartpijl-YYYYMMDD-HHMMSS.db (newest 48)
     every night  dartpijl-restore-test.timer ──► newest snapshot restored into a scratch copy
     every day    Proxmox Backup Server snapshot of the whole LXC
```

Why two listeners: the session cookie is `Secure`, so logging in needs HTTPS.
`tailscale serve` gives HTTPS on the tailnet but connects from `127.0.0.1`, so
Dartpijl cannot tell admins from proxied participants by address alone. Everything
on the admin port (loopback only) counts as the admin network; on the public
port `/admin` is a 404 for every outside address. `is_admin` is required on both.

## Quick install with `install.sh`

On a fresh Debian 12 or 13 machine, as root:

```sh
curl -fsSL https://raw.githubusercontent.com/KJELD-LRNT/dartpijl/main/install.sh | sudo bash
```

The script walks you through every step and asks before it changes anything
important:

1. **Checks:** root, x86-64, `apt` and glibc 2.36 or newer. On anything other
   than Debian 12/13 it warns and asks whether to continue.
2. **Release:** pick one from the GitHub releases (newest by default). The
   download is verified against its `.sha256`.
3. **Access:**
   - **A** the proxy (or Pangolin Newt) runs on this machine (recommended):
     Dartpijl listens on `127.0.0.1:8080` and trusts only `127.0.0.1`.
   - **B** the proxy runs elsewhere: Dartpijl listens on this machine's LAN address
     and trusts only that proxy's address.
   - The admin port (default `127.0.0.1:8081`) and the public URL used in
     invite links (e.g. `https://poule.example.nl`).
4. **Automatic results:** paste your DataSportsAPI secret key (`sk_live_…`,
   hidden while typing). The script checks it with one call and asks again
   when it is refused; leave it empty to enter results by hand (§5b).
5. **Install:** the `dartpijl` user, folders, binary, systemd units and the config.
   An existing config is never overwritten.
6. **First admin:** your name, e-mail and password (twice, hidden). The
   account is created at once; you log in on the Tailscale address.
7. **Start:** the service, the nightly restore test, a health check and a
   first backup.
8. **Tailscale:** installs it after you confirm (you need your own account),
   logs in and runs `tailscale serve --bg 8081`.

**Updating:** run the same command again. The script recognises the installed
version and offers the newer releases with their notes. It then:

1. makes a backup with the current version
2. runs a restore test of that backup with the **new** binary (live data untouched)
3. installs the new version and restarts
4. checks `/healthz`; if the new version doesn't come up it puts back the
   previous binary (`/usr/local/bin/dartpijl.vorige`) and the backup from step 1

| Option | |
| --- | --- |
| `--version v0.1.2` | install or update to this release (an older one too) |
| `--list` | show the releases |
| `--update` | update to the newest release without the menu |
| `--yes` | no questions, defaults only (proxy on this machine, ports 8080/8081). With `sudo -E`: `DARTPIJL_PUBLIC_URL`, the first admin from `DARTPIJL_ADMIN_EMAIL` + `DARTPIJL_PASSWORD` (+ `DARTPIJL_ADMIN_NAME`, otherwise an admin invite link is printed) and `DARTPIJL_DATASPORTSAPI_KEY`. Tailscale is never installed this way |
| `--uninstall` | remove the program and services; data, backups and config stay |
| `--uninstall --purge` | also remove all data, backups, config and the user. Asks twice, can't be undone |
| `--archive file.tar.gz` | use a downloaded package instead of GitHub |

Options go after `bash -s --`, e.g. `curl … | sudo bash -s -- --version v0.1.1`.
Everything is logged to `/var/log/dartpijl-install.log`.

## 1. Create the LXC (on the Proxmox host)

```sh
pveam update
pveam available | grep debian-12          # pick the current template name
pveam download local debian-12-standard_12.12-1_amd64.tar.zst

pct create 130 local:vztmpl/debian-12-standard_12.12-1_amd64.tar.zst \
  --hostname dartpijl --unprivileged 1 --features nesting=1 \
  --cores 1 --memory 512 --swap 512 --rootfs local-lvm:4 \
  --net0 name=eth0,bridge=vmbr0,ip=dhcp --onboot 1 --timezone Europe/Amsterdam
```

Use the bridge/VLAN of your other services (`bridge=vmbr0,tag=…`). Tailscale
needs `/dev/net/tun` inside the unprivileged container; add to
`/etc/pve/lxc/130.conf`:

```
lxc.cgroup2.devices.allow: c 10:200 rwm
lxc.mount.entry: /dev/net/tun dev/net/tun none bind,create=file
```

```sh
pct start 130
pct enter 130
apt-get update && apt-get -y upgrade && apt-get -y install curl
curl -fsSL https://raw.githubusercontent.com/KJELD-LRNT/dartpijl/main/install.sh | bash
```

Add the container to a **Proxmox Backup Server** job (mode *snapshot*, daily,
keep e.g. 14 dailies) under *Datacenter → Backup*.

## 2. Tailscale (admin access)

The installer does this for you; by hand:

```sh
curl -fsSL https://tailscale.com/install.sh | sh
tailscale up --hostname dartpijl
tailscale serve --bg 8081        # https://dartpijl.<tailnet>.ts.net → 127.0.0.1:8081
tailscale serve status
```

In the Tailscale admin console enable **MagicDNS** and **HTTPS certificates**.
Optionally restrict the node with an ACL so only your own devices (and those of
co-admins) can reach `dartpijl:443`.

Admins open `https://dartpijl.<tailnet>.ts.net/admin`. This is a different host
than the public URL, so you log in once more there (separate cookie).

**Admin via the public address as well (optional).** Want to reach `/admin`
through the normal domain too, e.g. from a phone without Tailscale? Add to
`/etc/dartpijl/dartpijl.toml`:

```toml
admin_public = true
```

and `systemctl restart dartpijl`. Every logged-in admin then gets `/admin` on
the public URL; participants still get a 403 there. The admin account is then
protected only by its password and the login protection (§3c), so give it a
strong, unique password. Remove the line to go back to Tailscale only.

## 3. Public access

### 3a. Pangolin with Newt in the LXC (recommended)

1. In Pangolin, create a **site** for the LXC (type *Newt*) and run the install
   command it shows **inside the Dartpijl LXC**. Check that the site is online. The
   Newt secret stays on the LXC, never in git.
2. Create a public **HTTP resource**, e.g. `poule.example.nl`, on that site, with
   one target: `http`, `127.0.0.1`, port `8080`. Keep the Host header as is.
3. **Authentication:** turn Pangolin SSO **off** for this resource.
   Participants have no Pangolin account; Dartpijl has its own invite-only login
   with rate limiting and lockouts (see 3c).
4. **Rules:** add a rule *Path* `/admin*` → **Block**. Dartpijl already answers 404
   there for outside addresses; this keeps it out of the proxy entirely.
5. Config stays as the installer wrote it: `bind = "127.0.0.1:8080"`,
   `trusted_proxies = ["127.0.0.1/32"]`, `cookie_secure = true`.

### 3b. Caddy on another machine

Install with option **B** (Dartpijl listens on the LXC address, trusts only the
Caddy host). Caddyfile:

```
poule.example.nl {
	@admin path /admin /admin/*
	respond @admin 404
	reverse_proxy 10.0.20.30:8080
}
```

Caddy sets `X-Forwarded-For` itself. On the Proxmox host or in the LXC allow
port 8080 only from the Caddy host (Proxmox firewall on the container, or
`nftables` in the LXC).

### 3c. Login protection (built in)

Behind a reverse proxy, fail2ban on the LXC would only see the proxy's address,
so Dartpijl does the job itself, using the real client IP from
`X-Forwarded-For` (only from `trusted_proxies`):

- 5 failed logins on one account within 15 minutes lock that account for 15 minutes;
- 20 failed logins from one IP within 15 minutes block that IP for 15 minutes;
- on top of that, `POST /login` and `POST /invite/…` are rate limited per IP
  (a burst of 10, then one every 3 seconds).

Every attempt is listed under **Beheer → Inlogpogingen** (kept 30 days). A
restart (`systemctl restart dartpijl`) lifts every lock at once, for when a
participant locked themselves out.

Failed logins are also logged to the journal, so a proxy-side fail2ban or
CrowdSec can act on them:

```
journalctl -u dartpijl | grep 'failed login'
# ... WARN dartpijl::routes::account: failed login ip=198.51.100.7 account=piet@example.nl
```

A fail2ban filter on the LXC, banning in the proxy rather than locally, would
match `failed login ip=<HOST>`.

Every page also sends a strict Content Security Policy (no inline scripts),
`X-Frame-Options`/`frame-ancestors 'none'`, a Permissions-Policy and, with
`cookie_secure = true`, HSTS.

## 4. Check it

From a device **outside** the tailnet (phone on 4G):

| Check | Expected |
| --- | --- |
| `https://poule.example.nl/healthz` | `ok` |
| `https://poule.example.nl/login` | Dutch login page, padlock in the browser |
| `https://poule.example.nl/admin` | 404 |

From your laptop on the tailnet:

| Check | Expected |
| --- | --- |
| `https://dartpijl.<tailnet>.ts.net/admin` | redirect to login, after login the *Beheer* page |
| `systemctl list-timers dartpijl*` | `dartpijl-restore-test.timer` scheduled |
| `ls /var/lib/dartpijl/backup` | at least one `dartpijl-*.db` |

Rate limiting is per real client IP. Ten wrong passwords from your phone
must not block a login from your laptop on another network; if they do, the
proxy isn't passing `X-Forwarded-For` or `trusted_proxies` is wrong.

## 5. First admin, tournament and invites

1. Log in with the account the installer created, on the `ts.net` address.
   Another admin: `printf '%s\n' 'wachtwoord…' | runuser -u dartpijl -- dartpijl --config /etc/dartpijl/dartpijl.toml create-user --name … --email … --admin`,
   or an admin invite link (`… invite --admin`, or *Uitnodiging maken* with *Maakt beheerder*).
2. *Beheer → Toernooi*: check name, first match and deadline (Dutch time).
3. *Beheer → Loting importeren*: click *Loting PDC WK 2026/27 laden* (the
   draw ships with Dartpijl, `draws/wk-2026-27.csv`), or upload your own CSV
   file, then check the categories under *Spelers & categorieën*.
4. *Beheer → Uitnodiging maken*: one link for work and one for friends, e.g.
   30 uses, 7 days. Co-admins get a link with *Maakt beheerder*.
5. Forgotten passwords: *Beheer → Deelnemers → Resetlink* makes a one-time
   link (24 hours) that you pass on yourself; using it signs the participant
   out everywhere and lifts a login lockout.

## 5b. Automatic results (DataSportsAPI)

With a free [DataSportsAPI](https://datasportsapi.com) key (100 calls a day)
Dartpijl fills in start times, results and stats (180's, highest finish,
average) by itself:

1. Create an account on **datasportsapi.com** and a *secret key*
   (`sk_live_…`).
2. The installer asks for it (and offers it again on an update when none is
   set). By hand: add it to `/etc/dartpijl/dartpijl.toml` and restart:

   ```toml
   datasportsapi_key = "sk_live_..."
   ```

   ```sh
   systemctl restart dartpijl
   ```

3. Link the draw at once instead of waiting for the match days (optional,
   one call per day):

   ```sh
   for d in 11 12 13 14 15 16 17 18 19; do
     runuser -u dartpijl -- dartpijl --config /etc/dartpijl/dartpijl.toml sync --date 2026-12-$d
   done
   ```

How it works:

- Every 20 minutes between 10:00 and 24:00 UTC today's matches, after
  midnight until 03:00 yesterday's, and every four hours the next two days
  (order of play). That stays around 60–80 calls a day.
- Players are linked by name (also abbreviated names such as "Kist C.").
- A match the source reports as in progress is locked for predictions at
  once, also when its start time was not known yet.
- A finished match is saved with its stats, the winner moves on and the
  standings are recomputed.
- **A result you enter yourself is never overwritten.** When the source
  disagrees you get a message on *Beheer → Automatische uitslagen*.
- A score that doesn't fit the best-of (e.g. legs instead of sets) is not
  saved but reported; enter that one by hand.
- Nine-darters are not in the source: tick them yourself.

The status, the calls left today and every message are on
*Beheer → Automatische uitslagen*, with a *Nu bijwerken* button.

## 6. Backups and restore

- **Hourly:** Dartpijl writes `VACUUM INTO` snapshots to `/var/lib/dartpijl/backup`
  (newest 48 kept; `backup_dir`/`backup_keep` in the config).
  `runuser -u dartpijl -- dartpijl --config /etc/dartpijl/dartpijl.toml backup` makes one now.
- **Nightly:** `dartpijl-restore-test.timer` restores the newest snapshot into a
  scratch copy, applies migrations, checks integrity and recomputes the
  standings. Result: `journalctl -u dartpijl-restore-test -n 5`.
- **Daily:** the PBS snapshot of the whole LXC.

Restore one snapshot (keeps the current database aside):

```sh
ls /var/lib/dartpijl/backup/
/usr/local/lib/dartpijl/restore.sh /var/lib/dartpijl/backup/dartpijl-20261215-180000.db
```

Restore test of the PBS backup (do this once before 11 December): restore the
latest backup to a **new** container id, start it without network and check
that Dartpijl starts and the data is there.

```sh
pct restore 931 <pbs-storage>:backup/ct/130/<timestamp> --storage local-lvm --unique 1
pct set 931 --net0 name=eth0,bridge=vmbr0,link_down=1
pct start 931 && pct exec 931 -- systemctl is-active dartpijl
pct exec 931 -- runuser -u dartpijl -- dartpijl --config /etc/dartpijl/dartpijl.toml restore-test
pct stop 931 && pct destroy 931
```

## 7. Updating and rolling back

Normally: run `install.sh` again (see above). Rolling back after a successful
update that later turns out wrong:

```sh
systemctl stop dartpijl
install -m 0755 /usr/local/bin/dartpijl.vorige /usr/local/bin/dartpijl
/usr/local/lib/dartpijl/restore.sh /var/lib/dartpijl/backup/<snapshot from before the update>
```

An older binary refuses to start on a database migrated by a newer one, so a
rollback always needs a snapshot from before the update.

During the tournament a hotfix without a release is possible from a machine
with Docker: `deploy/deploy.sh root@dartpijl` (backup, restore test, swap, restart).

## 8. Timeline

| When | What |
| --- | --- |
| before Sun 6 Dec | LXC, Tailscale, proxy and checks (§1–4); tournament and draw (§5) |
| Sun 6 Dec | invites out |
| before Thu 10 Dec | PBS restore test (§6); dress rehearsal on a scratch database: `dartpijl --db /tmp/sim.db simulate` |
| Thu 10 Dec | code freeze: last release before the tournament |
| Fri 11 Dec | teams and pre-tournament bonus questions lock at the deadline |
| during | results via `https://dartpijl.<tailnet>.ts.net/admin/uitslagen` after every session |

## Troubleshooting

| Symptom | Check |
| --- | --- |
| Service won't start | `journalctl -u dartpijl -n 50`. Config readable by group `dartpijl` (`ls -l /etc/dartpijl/dartpijl.toml`: `root dartpijl 640`), `admin_bind` on loopback and different from `bind`. |
| "Formulier verlopen" on every form | Clear the cookies for the site and make sure you use `https://`. |
| Login works but you're logged out at once | You're on plain `http://`; the cookie is `Secure`. Use the proxy URL or the `ts.net` URL. |
| `/admin` is 404 on the `ts.net` address | `tailscale serve status` must point at the **admin** port (8081), not 8080. |
| "Te veel pogingen" for everyone | The proxy doesn't send `X-Forwarded-For`, or `trusted_proxies` doesn't match the proxy's address. |
| Restore test fails | `journalctl -u dartpijl-restore-test -n 50`; check disk space with `df -h /var/lib/dartpijl`. |
