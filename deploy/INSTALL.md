# Installing Dartpijl in a Debian 12 LXC

Target: Proxmox VE, unprivileged Debian 12 LXC (1 vCPU, 512 MB RAM, 4 GB disk).
Everyone comes in through the reverse proxy (Pangolin or Caddy) over HTTPS;
`/admin` is on the same address and only lets in accounts with admin rights.

```
 participants and admins ──internet──► Pangolin (VPS: domain, TLS) ──tunnel──► Newt (in the LXC)
                                                                                 │
                                                                                 ▼
                                                                127.0.0.1:8080  dartpijl serve
                                                                                 │
                                                                 /var/lib/dartpijl/dartpijl.db
     every hour   dartpijl ──VACUUM INTO──► /var/lib/dartpijl/backup/dartpijl-YYYYMMDD-HHMMSS.db (newest 48)
     every night  dartpijl-restore-test.timer ──► newest snapshot restored into a scratch copy
     every day    Proxmox Backup Server snapshot of the whole LXC
```

The session cookie is `Secure`, so logging in needs HTTPS: always use the
proxy URL. `/admin` requires a logged-in account with `is_admin`; anyone else
gets a 403 (or the login page).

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
   - The port (default `8080`) and the public URL used in invite links
     (e.g. `https://poule.example.nl`).
4. **Automatic results:** say yes and press Enter for TheSportsDB's free key
   (`123`), or paste your own key (hidden while typing). The script checks it
   with one call and asks again when it is refused; say no to enter results
   by hand (§5b).
5. **Install:** the `dartpijl` user, folders, binary, systemd units and the config.
   An existing config is never overwritten.
6. **First admin:** your name, e-mail and password (twice, hidden). The
   account is created at once; you log in on the public URL.
7. **Start:** the service, the nightly restore test, a health check and a
   first backup.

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
| `--yes` | no questions, defaults only (proxy on this machine, port 8080). With `sudo -E`: `DARTPIJL_PUBLIC_URL`, the first admin from `DARTPIJL_ADMIN_EMAIL` + `DARTPIJL_PASSWORD` (+ `DARTPIJL_ADMIN_NAME`, otherwise an admin invite link is printed) and `DARTPIJL_DATASPORTSAPI_KEY` |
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

Use the bridge/VLAN of your other services (`bridge=vmbr0,tag=…`).

```sh
pct start 130
pct enter 130
apt-get update && apt-get -y upgrade && apt-get -y install curl
curl -fsSL https://raw.githubusercontent.com/KJELD-LRNT/dartpijl/main/install.sh | bash
```

Add the container to a **Proxmox Backup Server** job (mode *snapshot*, daily,
keep e.g. 14 dailies) under *Datacenter → Backup*.

## 2. Admin access

`/admin` is served on the public URL, to logged-in admins only. There is no
separate admin port or network any more. Give admin accounts a strong, unique
password: the login protection (§3c) applies to them as to everyone.

**Coming from v0.1.4 or older** (admin over Tailscale): the old
`admin_bind`, `admin_subnets` and `admin_public` lines in
`/etc/dartpijl/dartpijl.toml` are ignored, with a warning in the journal;
remove them when convenient. Then take down the old route and, if nothing
else uses it, Tailscale itself:

```sh
tailscale serve reset
apt-get remove tailscale      # optional
```

Also remove a `/admin` block rule from the proxy (§3), if you added one.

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
4. Config stays as the installer wrote it: `bind = "127.0.0.1:8080"`,
   `trusted_proxies = ["127.0.0.1/32"]`, `cookie_secure = true`.

### 3b. Caddy on another machine

Install with option **B** (Dartpijl listens on the LXC address, trusts only the
Caddy host). Caddyfile:

```
poule.example.nl {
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

From your phone on 4G (outside your home network):

| Check | Expected |
| --- | --- |
| `https://poule.example.nl/healthz` | `ok` |
| `https://poule.example.nl/login` | Dutch login page, padlock in the browser |
| `https://poule.example.nl/admin` | redirect to login, after login (as admin) the *Beheer* page |

In the LXC:

| Check | Expected |
| --- | --- |
| `systemctl list-timers dartpijl*` | `dartpijl-restore-test.timer` scheduled |
| `ls /var/lib/dartpijl/backup` | at least one `dartpijl-*.db` |

Rate limiting is per real client IP. Ten wrong passwords from your phone
must not block a login from your laptop on another network; if they do, the
proxy isn't passing `X-Forwarded-For` or `trusted_proxies` is wrong.

## 5. First admin, tournament and invites

1. Log in with the account the installer created, on the public URL.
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

## 5b. Automatic results (TheSportsDB)

[TheSportsDB](https://www.thesportsdb.com) has the World Championship (league
4554) for free. Dartpijl reads the day's order of play and results from it and
fills in start times and set scores by itself. The source has **no stats**
(180's, highest finish, average): enter those yourself when you want them.

1. The free key `123` is enough. With a paid Patreon key you get more calls
   per minute, but that is not needed.
2. The installer asks for it (Enter = `123`) and offers it again on an update
   when none is set. By hand: add it to `/etc/dartpijl/dartpijl.toml` and
   restart:

   ```toml
   thesportsdb_key = "123"
   ```

   ```sh
   systemctl restart dartpijl
   ```

3. Click *Nu bijwerken* on *Beheer → Automatische uitslagen* to link the
   draw at once. The free key allows about ten calls a minute, so one run
   fetches at most eight days; click again a minute later for the rest (or
   let the automatic runs do it).

Coming from DataSportsAPI (up to v0.1.8)? An update removes the old
`datasportsapi_*` settings (a copy of the old config stays in
`/etc/dartpijl/dartpijl.toml.vorige`) and asks for the new key. Participants,
teams, predictions and results are kept; only the provider links are reset and
filled again on the next run.

How it works:

- Every 20 minutes between 10:00 and 24:00 UTC today's matches, after
  midnight until 03:00 yesterday's, and every four hours the next two days
  (order of play), plus the days of matches that are not linked yet.
  At most eight days per run. Days with a started match that still has no result are
  fetched again (up to three days back).
- Players are linked by name (also abbreviated names and accents).
- The source gives the session start ("Afternoon Session (1230 GMT)"), not the
  time of each match. That time only fills a match without a start time; a
  time you entered stays. A day without a session header leaves the time
  empty: enter it yourself.
- A finished match is saved, the winner moves on and the standings are
  recomputed. Stats you entered are kept.
- **A result you enter yourself is never overwritten.** When the source
  disagrees you get a message on *Beheer → Automatische uitslagen*.
- A score that doesn't fit the best-of (e.g. legs instead of sets) is not
  saved but reported; enter that one by hand.
- When the source refuses the key (HTTP 401–403) the automatic runs stop
  until *Nu bijwerken* works again.

The status and every message are on *Beheer → Automatische uitslagen*, with a
*Nu bijwerken* button.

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
| before Sun 6 Dec | LXC, proxy and checks (§1–4); tournament and draw (§5) |
| Sun 6 Dec | invites out |
| before Thu 10 Dec | PBS restore test (§6); dress rehearsal on a scratch database: `dartpijl --db /tmp/sim.db simulate` |
| Thu 10 Dec | code freeze: last release before the tournament |
| Fri 11 Dec | teams and pre-tournament bonus questions lock at the deadline |
| during | results via `https://poule.example.nl/admin/uitslagen` (or automatic, §5b) after every session |

## Troubleshooting

| Symptom | Check |
| --- | --- |
| Service won't start | `journalctl -u dartpijl -n 50`. Config readable by group `dartpijl` (`ls -l /etc/dartpijl/dartpijl.toml`: `root dartpijl 640`). |
| "Formulier verlopen" on every form | Clear the cookies for the site and make sure you use `https://`. |
| Login works but you're logged out at once | You're on plain `http://`; the cookie is `Secure`. Use the proxy URL. |
| `/admin` gives "Geen toegang" | The account has no admin rights. Another admin can make a *Maakt beheerder* invite, or use `create-user --admin` in the LXC. |
| "Te veel pogingen" for everyone | The proxy doesn't send `X-Forwarded-For`, or `trusted_proxies` doesn't match the proxy's address. |
| Restore test fails | `journalctl -u dartpijl-restore-test -n 50`; check disk space with `df -h /var/lib/dartpijl`. |
