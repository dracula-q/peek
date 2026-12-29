# Peek на Linux: терминалы, оболочки и запасной рендер

Peek рассчитан на локальные файлы и stdin в большинстве Linux-терминалов с TTY. Fish, Kitty и Arch Linux не обязательны.

Дистрибутивы и эмуляторы, которые здесь не запускались, не объявляются проверенными.

## Запуск в Bash или Zsh

```bash
peek README.md
peek src/main.rs
peek -f md notes.txt
cat events.jsonl | peek
peek README.md sales.csv config.yaml
peek .
peek --diff old.txt new.txt
peek --git
peek --clipboard
peek --help
peek --version
```

Несколько файлов открываются во вкладках. При `cat file | peek` содержимое читается из pipe, клавиши — с TTY на stdout. Peek сохраняет pipe и подключает stdout как клавиатуру, поэтому `/dev/tty` не обязателен. Если stdout не терминал, peek завершается с `peek requires an interactive terminal on stdout`.

Автодополнения Bash:

```bash
mkdir -p ~/.local/share/bash-completion/completions
peek --completions bash > ~/.local/share/bash-completion/completions/peek
```

Автодополнения Zsh (каталог должен быть в `fpath`):

```zsh
mkdir -p ~/.zfunc
peek --completions zsh > ~/.zfunc/_peek
```

Сборка без глобальной установки:

```bash
cargo build --release
install -Dm755 target/release/peek ~/.local/bin/peek
```

Нужны Cargo с edition 2024 и stdout-терминал. Для pipe stdin клавиши берутся с этого TTY.

## Fish и Kitty

Fish поддерживается как одна из оболочек:

```fish
peek README.md sales.csv config.yaml
peek examples/banner.png
cat events.jsonl | peek
peek --completions fish > ~/.config/fish/completions/peek.fish
```

Kitty даёт пиксельный рендер картинок, inline-изображений Markdown, диаграмм и страниц PDF через Kitty Graphics Protocol, если терминал ответил на стартовый запрос. Тема `kitty` — набор цветов, её можно включить в любом эмуляторе (`-t kitty` или `T`).

## Запасной рендер без Kitty

Обычный текстовый файл графический протокол не опрашивает.

Для картинок, Markdown, SVG, видеопревью и PDF порядок такой:

1. Kitty Graphics, если терминал его подтвердил.
2. Иначе Sixel.
3. Иначе iTerm2, если терминал похож на этот протокол.
4. Иначе Unicode halfblocks.

Если stdin не TTY или запрос не удался, используется halfblocks. Картинка грубее, масштаб и панорама сохраняются. Подпись в статусе совпадает с фактическим протоколом: `Kitty Graphics`, `Sixel`, `iTerm2` или `Halfblocks`.

Запрос возможностей может ждать ответ терминала до ~2 с. Текстовый файл этой паузы не имеет.

WezTerm и Konsole в библиотеке `ratatui-image` могут отключить Kitty и Sixel; тогда остаётся iTerm2 или halfblocks. Это описание библиотеки, не результат прогона этих эмуляторов.

## Буфер обмена

Копирование:

1. `wl-copy`, если задан `WAYLAND_DISPLAY` и команда завершилась успешно.
2. Иначе `xclip` или `xsel`, если задан `DISPLAY`.
3. Иначе OSC 52. Сработает только если терминал принимает OSC 52.

`peek --clipboard` читает `wl-paste`. Если `wl-paste` нет, при `DISPLAY` пробуются `xclip` и `xsel`. Нет способа прочитать буфер — понятная ошибка, пустой снимок не открывается. Содержимое буфера в историю не пишется.

## Что нужно обязательно

- Linux с псевдотерминалом. Для pipe stdin клавиши берутся с TTY stdout.
- stdout — терминал.
- Для сборки: Cargo. Готовый бинарник для просмотра файлов Cargo не требует.

Сеть, URL-загрузка и SSH не используются. `http://` и `https://` из Markdown открываются только по явному действию: `$BROWSER` как бинарник плюс URL отдельным аргументом, иначе `xdg-open`. Схемы `javascript:`, `data:` и `mailto:` не открываются.

## Опциональные утилиты

Все ищутся в `PATH`. Нет утилиты — сообщение, процесс жив. Исключение: `--clipboard` нужен способ прочитать буфер.

| Утилита | Зачем | Если нет |
| :--- | :--- | :--- |
| `wl-copy` | Копирование в Wayland | `xclip`/`xsel` или OSC 52 |
| `wl-paste` | `peek --clipboard` | `xclip`/`xsel` на X11; иначе ошибка |
| `xclip` / `xsel` | Буфер на X11 | OSC 52 для записи |
| `xdg-open` или `$BROWSER` | http(s) по действию пользователя | Ссылка не открывается |
| `$VISUAL` / `$EDITOR` | Внешний редактор `e` | Остаётся встроенный `Ctrl-e` |
| `git` | Diff-режимы git, статусы, метки на полях | Сообщение; просмотр файла продолжается |
| `sqlite3` | SQLite | Сообщение |
| `7z` / `7zz` / `7za` | `.7z` | Сообщение; ZIP/TAR читаются без этой утилиты |
| `pdftotext` / `mutool` / `pdftoppm` / `pdfinfo` | При открытии PDF: текст, число страниц и растр | Встроенный разбор или текстовый режим |
| LaTeX-движок плюс `pdftoppm`/`pdftocairo` | Формулы после явного `d` | Исходник формулы |
| `resvg` / `rsvg-convert` | Полный SVG | Встроенный растеризатор фигур |
| `ffprobe` / `ffmpeg` | Видео | Сообщение, файл открывается |
| `ffplay` / `mpv` / `mpg123` | Звук | `Space` показывает ошибку |
| `pandoc` / `weasyprint` | PDF из Markdown | HTML-экспорт остаётся |

ZIP, TAR, gzip, DOCX, XLSX, ODS, IPYNB, CSV, JSON, YAML, TOML, hex, `.env` и обычные растры этих утилит не требуют. Оглавление Rust/Python/JS/Go строится встроенными грамматиками Tree-sitter; системная библиотека Tree-sitter не требуется.

Mermaid не входит в таблицу опциональных утилит: после явного `d` Peek рисует `flowchart`/`graph` и `sequenceDiagram` встроенной Unicode-схемой, без `mmdc`, Chromium и браузерных движков. По умолчанию виден исходник. Остальные виды остаются исходником. Подробности: `docs/role-md.md`.

Открытие PDF может запустить локальные `pdfinfo`, `pdftotext`, `pdftoppm` или `mutool`, если они есть в `PATH`. Это относится только к PDF, не к обычному текстовому файлу. `t` переключает текст и графику. Нет утилит — встроенный разбор или текстовый режим.

## Темы и цвет

- `kitty` (по умолчанию): ANSI и прозрачный фон терминала.
- `catppuccin-mocha`, `tokyo-night`, `light`: цвета RGB. Для них желателен truecolor; для работы TUI он не обязателен.

Мышь доступна там, где терминал шлёт mouse-события.

## Ограничения

- Только локальные пути и stdin.
- Нужен Unix TTY.
- OSC 52 может быть выключен в терминале.
- Пиксельный preview PDF, видео и формул требует опциональных утилит и графического протокола либо halfblocks после растеризации.
- Открытие PDF может вызвать `pdftotext`/`pdftoppm`/`pdfinfo`/`mutool` при наличии в `PATH`.
- Fish в работе программы не вызывается. `--completions fish` только печатает скрипт.
