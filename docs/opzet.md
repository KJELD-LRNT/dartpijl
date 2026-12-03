# WK Darts Poule 2026/27 – opzet

Dec 1, 2026 · @Kjeld

## Doel en uitgangspunten

Een eigen WK-dartspoule (naam **Dartpijl**, eerder werktitel Oche) voor vrienden en collega's, live voor de eerste pijl op 11 december 2026. Hij moet klein, snel en zonder onderhoud draaien in het homelab.

- **Taal en stack:** Rust, één binary, volledig Nederlandstalig. Dezelfde opbouw als de boekhoudapp.
- **Hosting:** unprivileged Debian LXC op Proxmox, back-up via PBS.
- **Toegang:** via Tailscale (intern) of de bestaande reverse proxy (Pangolin/Caddy) voor deelnemers buiten de tailnet.
- **Data:** SQLite, alles exporteerbaar naar CSV, net als bij de boekhoudapp.
- **Beheer:** jij als admin zet de loting erin en voert uitslagen in. Geen afhankelijkheid van een betaalde API.
- **Herbruikbaar:** toernooi is een record, dus volgend jaar (of de Premier League) opnieuw te gebruiken.

## Toernooi in het kort

Het PDC WK 2026/27 loopt van vrijdag 11 december 2026 tot de finale op zondag 3 januari 2027, voor het eerst in de Great Hall van Alexandra Palace ([Alexandra Palace](https://www.alexandrapalace.com/whats-on/world-darts-championship-2026-2027/)). Het is een knock-out met 128 spelers, 32 reekshoofden en zeven rondes ([Squawka](https://www.squawka.com/nl/?p=44685)).

| Ronde | Partijen | Best of (sets) | Periode |
| --- | --- | --- | --- |
| 1 (laatste 128) | 64 | 5 | 11 t/m 19 dec |
| 2 (laatste 64) | 32 | 5\* | na ronde 1 |
| 3 (laatste 32) | 16 | 7\* | rond kerst |
| 4 (laatste 16) | 8 | 7\* | na kerstpauze |
| Kwartfinale | 4 | 9 | rond oud & nieuw |
| Halve finale | 2 | 11 | 2 jan\* |
| Finale | 1 | 13 | zo 3 jan |

\*Overgenomen van de vorige editie, nog checken tegen het officiële schema ([ESPN](https://www.espn.com/boxing/story/_/id/3599)). Kerstpauze 24–27 december ([Eventmasters](https://www.eventmasters.co.uk/news/pdc-world-darts-championship-2026-27-dates-confirmed-for-ally-pally-bonanza.html)).

Voor de app betekent dit: 127 partijen, zeven rondes, één knock-outboom. De sessies starten 's middags rond 12:30 en 's avonds rond 19:00 GMT ([Flashscore](https://www.flashscore.com/news/darts-world-championship-2026-date-schedule-where-to-watch/4Ww0cusn/)), dus deadlines per sessie werken goed.

## Spelvormen en leukste functies

Versie 1 combineert drie spelvormen in één klassement: een dartsmanager-team, voorspellingen per partij en bonusvragen. Die mix komt overeen met de twee vormen die in Nederland het meest gespeeld worden: het Scorito-model en de klassieke kantoorpoule ([pouletips.nl](https://pouletips.nl/wk-darts/)).

**1. Dartsmanager-team (kern).** Zoals de Scorito Dartsmanager: je kiest spelers uit categorieën A tot en met F en scoort per ronde die ze overleven, oplopend per ronde. Spelers uit lagere categorieën leveren meer op, en de aanvoerder telt drie keer in de eerste vier rondes en vier keer vanaf de kwartfinale ([pouletips.nl – Scorito](https://pouletips.nl/wk-darts/scorito/)). Dat maakt de outsiders interessant, en die zijn er op het WK genoeg ([pouletips.nl – verrassingen](https://pouletips.nl/blog/wk-darts-grootste-verrassingen/)).

**2. Voorspellen per partij.** Winnaar en exacte setstand, gesloten bij de start van de sessie. Een joker per ronde verdubbelt de punten van één partij.

**3. Bonusvragen.** De klassieke vragen: wereldkampioen, finalisten, grootste verrassing, totaal aantal 180's en hoogste uitgooi ([pouletips.nl](https://pouletips.nl/wk-darts/)). Ter referentie: het toernooirecord staat op 1.127 keer 180 en er zijn 16 negendarters gegooid op het PDC WK ([pouletips.nl – records](https://pouletips.nl/blog/wk-darts-records/)). Daarnaast rondebonussen zoals "hoeveel 180's gooien de top-4 reekshoofden samen in ronde 2?" ([boards.ie](https://www.boards.ie/discussion/2058033903/fantasy-world-championship-2020)).

**Extra's die de poule leuk maken**

| Functie | Wat het doet | Versie |
| --- | --- | --- |
| Live klassement met pijltjes | Stijgers en dalers sinds de vorige sessie | v1 |
| Meest gekozen speler | % deelnemers per speler, en wie hem als aanvoerder heeft | v1 |
| Stuntmelder | Banner als een ongeplaatste speler een reekshoofd uitschakelt, met wie er punten scoorden | v1 |
| Teamvergelijking | Jouw team naast dat van een ander, verschil in spelers | v1 |
| Dagwinnaar | Wie de meeste punten pakte in een sessie | v1 |
| Ally Pally-badges | Bijv. "Negendarter-voorspeller", "Underdog-koning", "Rode lantaarn" | v2 |
| Mini-poules | Apart klassement voor werk en vrienden | v2 |
| Tiebreaker | Aantal 180's in de finale | v1 |

## Puntentelling

Alle getallen hieronder zijn een voorstel. Ze staan in een `scoring`-tabel per toernooi, dus je kunt ze tot de deadline aanpassen zonder te deployen. Na de deadline worden ze vergrendeld.

**Team:** 12 spelers, 2 per categorie (A = top-8 reekshoofden … F = kwalificanten en debutanten), plus 1 aanvoerder. Indiening sluit bij de eerste partij op 11 december.

| Ronde gewonnen | Basispunten | Aanvoerder |
| --- | --- | --- |
| Ronde 1 | 5 | ×3 |
| Ronde 2 | 10 | ×3 |
| Ronde 3 | 15 | ×3 |
| Ronde 4 | 20 | ×3 |
| Kwartfinale | 30 | ×4 |
| Halve finale | 40 | ×4 |
| Finale (wereldkampioen) | 60 | ×4 |

Categorie-indeling (vanaf v0.1.4, meer keus onder de reekshoofden 17–32): A = reekshoofden 1–8, B = 9–16, C = 17–24, D = 25–32, E = ongeplaatst met Tour Card, F = kwalificanten en debutanten.

Categoriefactor op de basispunten: A ×1, B ×1,25, C ×1,5, D ×1,75, E ×2, F ×3.

**Per partij:** juiste winnaar 2 punten, exacte setstand +3, joker verdubbelt (1 per ronde).

**Bonusvragen (sluiten op 11 december):**

| Vraag | Punten |
| --- | --- |
| Wereldkampioen | 25 |
| Elke juiste finalist | 10 |
| Grootste verrassing (laagst geplaatste in de kwartfinale) | 10 |
| Totaal aantal 180's (dichtstbij / binnen 25) | 15 / 5 |
| Hoogste uitgooi van het toernooi | 10 |
| Valt er een negendarter? | 5 |
| Rondebonus (admin stelt per ronde 1 vraag) | 5 |

**Gelijke stand:** eerst het aantal 180's in de finale (dichtstbij), daarna het vroegste inleveren.

## Architectuur en stack

De hele app draait als één proces met één SQLite-bestand. Er is geen aparte database, cache of queue, want 127 partijen en een paar dozijn deelnemers vragen daar niet om.

&#91;embedded content: architectuur · publiek via proxy, admin via Tailscale\]

Deelnemers komen via de reverse proxy binnen, jij beheert via Tailscale. Back-ups gaan per uur naar bestanden in de LXC en per dag via PBS.

- **Web:** Axum + Askama-templates + htmx, Pico.css of een eigen minimaal stylesheet, geen JS-build.
- **Data:** sqlx met compile-time-gecontroleerde queries en migraties in de repo.
- **Achtergrondtaak:** een `tokio::interval` die elke minuut de sessies op slot zet en het klassement ververst.
- **Config:** `dartpijl.toml` (database-pad, bind-adres, vertrouwde proxy-IP's, admin-subnet 100.64.0.0/10).

## Datamodel

De database is SQLite met sqlx-migraties en bevat twaalf tabellen. Punten worden niet opgeslagen maar uit de uitslagen berekend, met een cachetabel voor het klassement. Wijzig je een uitslag, dan klopt alles meteen weer.

| Tabel | Belangrijkste velden |
| --- | --- |
| `users` | id, naam, e-mail, password\_hash (argon2), is\_admin, created\_at |
| `invites` | token (random 32 bytes), aangemaakt\_door, max\_gebruik, verloopt\_op |
| `sessions` | id, user\_id, verloopt\_op (cookie, HttpOnly, Secure, SameSite=Lax) |
| `tournaments` | id, naam, start\_at, deadline\_at, locked |
| `scoring` | tournament\_id, sleutel, waarde (alle punten uit de vorige sectie) |
| `players` | id, naam, land, seed, categorie A–F, foto\_url (optioneel) |
| `matches` | id, ronde 1–7, slot, player1\_id, player2\_id, best\_of, start\_at, sets1, sets2, winner\_id, status, next\_match\_id |
| `match_stats` | match\_id, player\_id, aantal\_180, hoogste\_finish, gemiddelde, negendarter |
| `teams` | user\_id, tournament\_id, captain\_id, ingediend\_op |
| `team_picks` | team\_id, player\_id (check: 2 per categorie) |
| `predictions` | user\_id, match\_id, winner\_id, sets\_w, sets\_l, joker |
| `bonus_questions` / `bonus_answers` | vraag, type (speler/getal/ja-nee), sluit\_op, juist\_antwoord / user\_id, antwoord |

Keuzes:

- `next_match_id` vormt de knock-outboom: de winnaar schuift automatisch door naar de volgende partij.
- Vergrendeling gebeurt in de server op basis van `start_at`/`deadline_at`, nooit alleen in de UI.
- Een `audit_log` (wie wijzigde welke uitslag) is goedkoop en voorkomt discussie in de groepsapp.

## Uitslagen invoeren en databronnen

Uitslagen voer je zelf in via een mobiel adminscherm. Voor een poule van deze omvang is dat het betrouwbaarst: een complete sessie kost zo'n twee minuten.

| Bron | Wat | Kosten | Gebruik |
| --- | --- | --- | --- |
| Handmatig (admin) | Setstand, 180's, hoogste finish, negendarter | gratis | **v1, primair** |
| CSV-import loting | 128 spelers + seeds + ronde-1-partijen | gratis | v1, eenmalig |
| [sporting-events.org](https://sporting-events.org/data/pdc-world-championship/) | Gratis CSV/JSON en .ics met speeldata | gratis | optioneel, alleen speeltijden |
| [Sportradar](https://developer.sportradar.com/darts/reference) / [Statorium](https://statorium.com/darts-api) | Live scores, 180's, finishes, schema | betaald, API-key | niet nodig |

In het adminscherm vul je per partij in: sets, 180's per speler, hoogste finish en een vinkje voor de negendarter. De winnaar volgt uit de sets en schuift automatisch door.

Voor de import zet je de loting in een CSV (`ronde;slot;speler1;seed1;speler2;seed2;start_at`). De categorieën A–F leidt de app af uit de seed; die kun je daarna nog aanpassen.

## Schermen en routes

Er zijn acht deelnemersschermen en vier adminschermen, mobile-first, met server-rendered Askama-templates en htmx voor kleine updates (joker aan/uit, opslaan per partij).

| Route | Scherm | Voor |
| --- | --- | --- |
| `/` | Klassement + stuntmelder + dagwinnaar | iedereen |
| `/team` | Team kiezen: 6 categorieën, 2 per categorie, aanvoerder | deelnemer |
| `/voorspellen` | Partijen per sessie, winnaar + setstand + joker | deelnemer |
| `/bonus` | Bonusvragen en rondebonus | deelnemer |
| `/schema` | Knock-outboom met uitslagen | iedereen |
| `/spelers` | Meest gekozen spelers en aanvoerders | iedereen (na deadline) |
| `/deelnemer/{id}` | Team en punten van een ander, vergelijken | iedereen (na deadline) |
| `/invite/{token}` · `/login` | Registreren via invite, inloggen | publiek |
| `/admin/import` | Loting-CSV importeren | admin |
| `/admin/uitslagen` | Uitslag + stats per partij | admin |
| `/admin/bonus` · `/admin/scoring` | Vragen en punten beheren | admin |
| `/admin/export` | CSV-export van alle tabellen | admin |

Teams en voorspellingen van anderen zie je pas na de deadline, zodat niemand kan afkijken. `/healthz` is er voor monitoring.

## Deployment, back-up en security

De app draait als één musl-binary onder systemd in een kleine unprivileged LXC. Deelnemers komen binnen via de reverse proxy, beheer gaat via Tailscale.

**LXC**

- Debian 12, unprivileged, 1 vCPU, 512 MB RAM, 4 GB disk, eigen VLAN/bridge zoals je andere services.
- Gebruiker `dartpijl` zonder shell, binary in `/opt/dartpijl`, data in `/var/lib/dartpijl/dartpijl.db`, config in `/etc/dartpijl/dartpijl.toml`.
- systemd-unit met `ProtectSystem=strict`, `NoNewPrivileges=yes`, `ReadWritePaths=/var/lib/dartpijl`, luistert alleen op `127.0.0.1:8080` of het LXC-IP.
- Bouwen op je dev-machine met `cargo build --release --target x86_64-unknown-linux-musl`, uitrollen met `scp` + `systemctl restart`, of later een klein `deploy.sh`.

**Ontsluiting**

- Publiek: Pangolin/Caddy → LXC, TLS op de proxy, `X-Forwarded-For` vertrouwen alleen van het proxy-IP.
- Admin: `/admin` alleen bereikbaar via het Tailscale-IP. Dit regel je met een padfilter in de proxy of een middleware die het bron-IP checkt, plus `is_admin`.

**Security**

- argon2id-wachtwoorden, invite-tokens eenmalig en met een vervaldatum, CSRF-token op alle POST's.
- Rate limit op `/login` en `/invite` (tower-governor).
- Geen e-mail nodig; wachtwoord vergeten = jij maakt een reset-link.

**Back-up**

- PBS-snapshot van de LXC, dagelijks.
- Daarnaast elk uur `VACUUM INTO` naar `/var/lib/dartpijl/backup/` (laatste 48 bewaard), zodat een herstel naar een willekeurig uur kan zonder de hele LXC terug te zetten.
- CSV-export als laatste vangnet en voor de eindstand.

## Bouwplan (met Claude Code)

Het plan heeft 9 dagen tot de eerste pijl. De invites gaan uiterlijk zondag 6 december de deur uit, want deelnemers hebben dan nog vijf dagen om een team te kiezen. Alles wat pas na de deadline zichtbaar is, mag tijdens het toernooi nog live komen.

**Fase 0 – Fundament (wo 2 – do 3 dec)**

- [x] Repo + `CLAUDE.md` met conventies: Nederlandstalige UI, sqlx offline mode, geen `unwrap()` in handlers, `cargo clippy -D warnings`
- [x] Crates: `axum`, `tokio`, `sqlx` (sqlite), `askama`, `tower-http`, `tower-sessions`, `argon2`, `time`, `serde`, `csv`, `tracing`, `tower_governor`
- [x] Migraties voor alle tabellen uit het datamodel
- [x] Auth: invite-link → registreren → login → sessie, admin-vlag
- [ ] LXC aanmaken, systemd-unit, proxyroute, `/healthz` publiek bereikbaar

**Fase 1 – Inschrijven (vr 4 – za 5 dec)**

- [x] Loting-CSV importeren, categorieën A–F uit seeds, handmatig bijstellen
- [x] `/team`: 2 per categorie, aanvoerder, server-side validatie, slot op de deadline
- [x] `/bonus` met de vaste vragen
- [x] Scoringtabel met de standaardwaarden
- [ ] **Zo 6 dec: invites versturen**

**Fase 2 – Toernooimotor (zo 6 – wo 9 dec)**

- [x] `/voorspellen` per sessie + joker, slot op `start_at`
- [x] `/admin/uitslagen`: sets + stats, winnaar schuift door via `next_match_id`
- [x] Scoring-engine als pure functie (`fn score(&Toernooi, &Deelnemer) -> Punten`) met unittests per regel
- [x] Klassement + cache, herberekenen na elke uitslag
- [ ] Uurlijkse `VACUUM INTO`-back-up + PBS-job

**Fase 3 – Generale repetitie (do 10 dec)**

- [x] Dummytoernooi: 127 gesimuleerde uitslagen, klassement handmatig narekenen voor 2 deelnemers
- [ ] Restore-test van een back-up naar een test-LXC
- [ ] Code freeze; fr 11 dec 12:30 GMT gaan de teams op slot

**Fase 4 – Tijdens het toernooi (tot ca. 19 dec)**

- [x] `/spelers` (meest gekozen), `/deelnemer/{id}`, stuntmelder, dagwinnaar, pijltjes in het klassement
- [x] Rondebonusvraag per ronde

**Na het toernooi (v2):** badges, mini-poules, en het toernooi generiek maken voor Premier League of World Matchplay.

**Openstaande vragen voor jou**

1. Hoeveel deelnemers verwacht je ongeveer, en is het één poule of later ook werk/vrienden apart?
2. Op welk (sub)domein komt de app, en via Pangolin of Caddy?
3. Wie zijn naast jou admin en mogen uitslagen invoeren?
4. ~~Akkoord met de categorie-indeling A = seeds 1–8, B = 9–16, C = 17–32, D = ongeplaatst met Tour Card, E = Tour-kwalificanten, F = regionale kwalificanten?~~ Gewijzigd in v0.1.4: C = 17–24, D = 25–32, E = ongeplaatst met Tour Card, F = alle kwalificanten en debutanten.
5. Is er een inleg of prijs? Zo ja, dan bijhouden in de app of daarbuiten?
6. Teamgrootte 12 (2 per categorie) of groter, zoals Scorito met 20?

## Bronnen

- [Alexandra Palace – WK 2026/27](https://www.alexandrapalace.com/whats-on/world-darts-championship-2026-2027/)
- [Squawka – Format WK Darts 2026/27](https://www.squawka.com/nl/?p=44685)
- [pouletips.nl – WK darts](https://pouletips.nl/wk-darts/) · [Scorito-tips](https://pouletips.nl/wk-darts/scorito/) · [Records](https://pouletips.nl/blog/wk-darts-records/)
- [Eventmasters – data 2026/27](https://www.eventmasters.co.uk/news/pdc-world-darts-championship-2026-27-dates-confirmed-for-ally-pally-bonanza.html)
- [Flashscore – schema](https://www.flashscore.com/news/darts-world-championship-2026-date-schedule-where-to-watch/4Ww0cusn/)
