# Сборка и проверка Papka

## Выпуск через GitHub Actions

[Windows portable EXE (manual)](../.github/workflows/windows-portable.yml)
поддерживает два режима. Для беты на ветке `feat/ui-motion-2` используется
[запрос на выпуск](UPDATES.md#выпуск-новой-версии): публикацию запускает
push с изменением `.github/beta-release-request.txt`. Обычный push без
изменения этого файла не публикует новую версию.

Перед такой публикацией Actions проверяет рабочую область, ядро, CLI
и интерфейс, собирает `Papka.exe`, проверяет его в окне с одной, двумя
и четырьмя панелями и сохраняет снимки. Для отдельной ручной сборки без
выпуска в Run workflow нужно **снять** флажок publish.

Красная сборка: открыть упавший шаг и прочитать лог. EXE не подписан,
Windows при первом запуске показывает предупреждение SmartScreen.

## Локальные проверки (Linux или Windows)

```
cargo test --workspace
cargo check --workspace --all-targets --target x86_64-pc-windows-gnu
rustc --edition=2024 --test crates/desktop/src/layout.rs -o /tmp/lt && /tmp/lt
rustc --edition=2024 --test crates/desktop/src/palette.rs -o /tmp/pt && /tmp/pt
```

На Linux для этого нужны пакеты `libxkbcommon-dev`, `libxkbcommon-x11-dev`
(тесты интерфейса) и `mingw-w64` с целью `x86_64-pc-windows-gnu`
(Windows-проверка). Для запуска окна в Xvfb (`tools/ui-smoke`) —
`xvfb`, `openbox`, `xcompmgr`, `xdotool`, `x11-utils`, `imagemagick` и
программный Vulkan `mesa-vulkan-drivers`.

На Windows: Rust stable и MSVC Build Tools, затем
`cargo run -p filemanager-desktop --release`.

## Что на Linux не проверить

Перетаскивание с Проводником, контекстное меню и миниатюры Windows
Shell, предпросмотр Office/PDF, Корзину, диски и обновление программы.
Это проверяется только на собранном EXE по [SMOKE_TEST.md](SMOKE_TEST.md).
