# Checkpoint — multipool

Catatan status proyek per **1 Desember 2026**, versi **3.0.0** (Rust).

- **Repo ini (`firefuck/MTP`)**: versi Rust (v3).
- **`firefuck/multipool`**: versi Node.js (v2.3) tetap dipakai & dipelihara di sana, termasuk suite e2e + mock upstream (`test/`).

## Ringkasan

**multipool** adalah gateway API key multi-provider: banyak provider LLM / REST (Zro, OpenRouter, Groq, Anthropic, Gemini, Context.dev, dll.), tiap provider punya **pool key** sendiri, semua diatur dari **satu dashboard** dan **REST API admin**, dan klien memanggilnya lewat **satu endpoint OpenAI-compatible**.

- **Gateway key** `mtp_…` — per provider, atau **master key** untuk semua provider.
- **Token admin** `mtpa_…` — untuk REST API `/admin/api/*` tanpa login dashboard.
- Server = **satu binary Rust ±10 MB** (dashboard, SQLite, dan TUI di dalamnya).

## Riwayat versi

| Versi | Isi |
|---|---|
| v1.0 | zro-pool asli (dragovics): pool key Zro + dashboard, Node.js |
| v2.0 | Multi-pool: banyak provider dalam satu instance, gateway key per pool / master, `/p/{slug}/v1`, auto-routing by model, REST API admin + token |
| v2.1 | Provider non-OpenAI: Anthropic & Gemini (terjemahan request/response/streaming/tool calling), pool generic (mis. Context.dev), auth upstream bearer / header / query |
| v2.2 | Model sama di beberapa provider tanpa prefix → ditolak 400 `ambiguous_model`; halaman Usage per provider/model/gateway key; retensi log 30 hari |
| v2.3 | Dashboard bertab (Dashboard · Provider · Usage · Terminal · OAuth · Setting), optimasi cache, log live + TUI, OAuth2 upstream |
| rename | zro-pool → **multipool**, prefix key `mtp_` / `mtpa_` (prefix lama `zrp_` / `zra_` tetap diterima) |
| **v3.0** | **Server ditulis ulang ke Rust** — perilaku, API, dan skema database identik dengan v2.3 |

## Fitur utama

- **Routing**: `/p/{slug}/v1/*` (provider tertentu) atau `/v1/*`. Master key memilih provider dari model: prefix `slug/model` → pola model provider → daftar model provider → provider default. Model ambigu → 400 + daftar kandidat.
- **Pool key**: mode Cache-Affinity (default) / No-Rotate / Round-Robin, batas concurrency per key, antrean, failover otomatis (429/402/409/5xx → cooldown, 401/403 → key mati).
- **Format API per provider**: `openai` (passthrough), `anthropic`, `gemini` (klien OpenAI diterjemahkan, termasuk streaming & tool calling), `generic` (REST apa saja).
- **Cache**: `cache_control` otomatis untuk Anthropic, sticky wait affinity, `prompt_cache_key` opsional untuk OpenAI-compatible, cache read/write dicatat terpisah.
- **OAuth2 upstream**: authorization code + PKCE, client credentials, refresh token; access token diperbarui otomatis dan saat 401. Preset Google (Vertex/Gemini API) dan Microsoft Entra (Azure OpenAI).
- **Pemantauan**: tab Usage (grafik per provider, rasio cache, saran), tab Terminal (log live SSE), `multipool tui` di terminal server.

## Struktur kode

```
src/
  main.rs      server, subcommand (tui, healthcheck), tugas retensi, shutdown
  db.rs        skema SQLite + migrasi v1 → v3, file DB lama tetap terbaca
  auth.rs      scrypt (kompatibel hash versi Node), sesi cookie HMAC, token admin
  pool.rs      KeyPool per provider: pemilihan key, antrean, cooldown, lease
  adapters.rs  format API + terjemahan OpenAI ↔ Anthropic ↔ Gemini (termasuk SSE)
  proxy.rs     endpoint /v1 & /p/{slug}/v1, failover, streaming, pencatatan log
  oauth.rs     OAuth2 upstream
  admin.rs     REST API /admin/api/*, callback OAuth, dashboard tertanam
  logbus.rs    siaran log live
  tui.rs       multipool tui
public/        dashboard (HTML/CSS/JS tanpa dependency), ditanam ke binary
deploy/        unit systemd + contoh Caddyfile
```

## Menjalankan

```bash
cargo build --release
./target/release/multipool                       # dashboard :3600/admin, API :3600/v1
MTP_URL=http://127.0.0.1:3600 MTP_TOKEN=mtpa_... ./target/release/multipool tui
docker compose up -d --build                     # image distroless, non-root, volume multipool_data
# e2e (dari checkout firefuck/multipool):
E2E_SERVER=$PWD/target/release/multipool node ../multipool/test/e2e.mjs
```

Env penting: `PORT`, `ADMIN_USER`, `ADMIN_PASSWORD`, `DB_PATH`, `TRUST_PROXY`, `PUBLIC_URL`, `LOG_RETENTION_DAYS`, `STREAM_FIRST_BYTE_TIMEOUT_MS`, `UPSTREAM_CONNECT_TIMEOUT_MS`, `WARMUP_INTERVAL_MS`, `ZRO_BASE_URL` (opsional). Detail: `README.md`, kontrak teknis: `SPEC.md`.

## Status verifikasi

- ✅ e2e 39/39 lulus terhadap binary Rust dan versi Node (termasuk failover key yang menggantung).
- ✅ Database dari versi Node terbaca utuh (password, key, statistik, gateway key).
- ✅ Dashboard dicek di browser: semua tab, drawer, popup OAuth, log live, tampilan HP.
- ✅ Image runtime distroless: healthcheck *healthy*, non-root, data bertahan setelah restart.
- ✅ Benchmark kasar (mock lokal, 50 klien, 4 core): ±4.500 req/s, p50 9 ms / p99 27 ms (versi Node: ±2.800 req/s, 14 / 54 ms).
- ✅ Tuning latensi (mock dengan handshake 150 ms & /models 1,5 dtk): request pertama/setelah idle ±5 ms (dulu ±155 ms), cache model basi ±2 ms (dulu ±1,5 dtk), key menggantung dialihkan dalam `STREAM_FIRST_BYTE_TIMEOUT_MS` (dulu menunggu klien timeout).

## Belum diuji / pekerjaan berikutnya

- [ ] Uji dengan provider asli (Zro, OpenRouter, Anthropic, Gemini, Context.dev) — semua tes memakai mock.
- [ ] Uji OAuth dengan Google / Microsoft Entra sungguhan.
- [ ] `docker build` penuh dari Dockerfile di jaringan normal (di lingkungan pengembangan terhambat rate limit Docker Hub; tahap build & runtime sudah diuji terpisah). Kalau kena rate limit: `--build-arg RUST_IMAGE=public.ecr.aws/docker/library/rust:1-bookworm`.
- [ ] Upgrade dari deploy lama: salin volume Docker `zro_data` → `multipool_data` (langkah di README), backup file `.db` dulu.
- [ ] Rahasia (API key upstream, client secret & refresh token OAuth) tersimpan apa adanya di SQLite — batasi akses file DB; enkripsi at-rest bisa jadi pekerjaan berikutnya.
