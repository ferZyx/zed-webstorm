---
name: github-push-ssh
description: "Пушить форк только по SSH (origin = git@github.com:ferZyx/zed-webstorm.git): по HTTPS через gh GitHub отклоняет push из-за .github/workflows"
metadata:
  type: reference
---
# Push форка — по SSH

- `origin` = `git@github.com:ferZyx/zed-webstorm.git` (SSH). Так и держать.
- По HTTPS (токен `gh`) push отклоняется: в истории upstream лежат `.github/workflows/*`, а GitHub требует у OAuth-токена scope `workflow`. У токена `gh` его нет. Push по SSH-ключу этого scope не требует — поэтому SSH.
- `gh auth refresh -s workflow` не нужен. Из чата Claude Code (`!`-команда, вкладка терминала панели) он всё равно не проходит: device-flow ждёт Enter и ввода кода в браузере, а оболочка обрывается. Если когда-нибудь понадобится — только в обычном приложении «Терминал» macOS руками пользователя.
- GitHub Actions в репозитории выключены (`actions/permissions enabled=false`): иначе каждый push запускал бы всю CI upstream Zed (CI Zed огромная и форку не нужна).
