# Project Instructions (portfolio-cms)

## MANDATORY FIRST STEP (READ BEFORE ACTING)

Before answering any question, planning, or editing any file in this repository:

1. **Read `context/README.md`** using your file-reading tool.
2. **Read the 1–2 relevant doc(s)** from the table below based on the task.
3. **Do NOT read the entire `context/` folder at once**—load only what matches the task to preserve context.
4. **Do NOT guess** routes, schemas, commands, or conventions when a `context/` file covers them. If unsure, start with `context/architecture.md` and `context/development.md`.

## Context Lookup Table

| Task / Topic | Read First |
|---|---|
| Overview, stack, common tasks | `context/README.md` |
| Code structure, layers, routes, section registry, managed state | `context/architecture.md` |
| Local setup, env vars, `just` recipes, rustdoc, troubleshooting | `context/development.md` |
| Database tables, relations, migrations, seed/export, resetting | `context/database.md` |
| Revisions, undo, History tab, preview/restore | `context/content-history.md` |
| Error types, JSON error contract, `ErrorCode`, catchers | `context/errors.md` |
| Logging (only `ERROR` saved), rotation, Error ref tracing | `context/logging.md` |
| Tests (unit, doc, repo, HTTP, registry, CSS lint, Playwright) | `context/testing.md` |
| Translations, `t()`, `lang`, Indonesian `/id` | `context/i18n.md` |
| Frontend structure, ES modules, pill slider, API envelope | `context/ui-and-design.md` |
| Design tokens, theme folders, switching themes | `context/themes.md` |
| Image uploads, WebP variants, `responsive_image` | `context/images.md` |
| Uploads vs content, Canva migration history | `context/media-and-migration.md` |
| Adding a new page or route | `context/how-to-add-a-page.md` |
| Adding a new section type | `context/how-to-add-a-section-type.md` |
| VPS deployment, systemd, nginx, deploy/rollback | `context/deployment.md` |
| Backups and restore | `context/backup-and-restore.md` |
| Architectural decisions (why Postgres, Diesel, Tera, etc.) | `context/decisions.md` |

### Per-Page Docs (`context/pages/`)

- Home page: `context/pages/home.md`
- Work detail page: `context/pages/work-detail.md`
- Admin shell & login flow: `context/pages/admin.md`
- Styleguide: `context/pages/styleguide.md`
- Error page: `context/pages/error.md`

For section-specific frontend docs, also check `static/sections/<type>/README.md`.

## Key Repo Rules

1. **Layer rules**: Handler (`src/routes/`) → Service (`src/services/`) → Repo (`src/db/repo/`). Handlers must not contain SQL or validation logic.
2. **Error contract**: `/api/*` returns a JSON envelope; page routes return HTML. Use `AppError` everywhere.
3. **Admin security**: Session cookie (`cms_session`), SameOrigin guard on unsafe methods, argon2id password hashes.
4. **Content model**: Normalized PostgreSQL tables; every save also writes a JSONB snapshot for undo/history (`context/content-history.md`).
5. **No frontend build step**: Public pages use Tera templates; `/admin` uses native ES modules + Bootstrap 5.3 + plain CSS.
6. **Before finishing code changes**: Check `just fmt`, `just lint`, `just test` (see `context/testing.md` and `context/development.md`).

## Response Checklist

- Did you read `context/README.md` or the relevant `context/*.md` file(s) before responding?
- Cite the exact `context/*.md` file(s) you used when explaining architecture or conventions.
