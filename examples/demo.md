# PEEK — Native Terminal File Viewer for Kitty

![PEEK Telemetry & Kitty Graphics Banner](banner.png)

> [!TIP]
> Press `t` or `Tab` to toggle and navigate the **Outline sidebar**, `W` to switch between readable (92 cols) and full width, `i` to inspect the inline image above larger, and `y` to copy the nearest code block!

## Why PEEK?

Everyday terminal workflows involve inspecting **Markdown docs**, *structured configs*, ~~ugly raw CSV dumps~~, and `JSONL` event streams. PEEK opens them in milliseconds, adapts to Kitty's ANSI colors (`T` to switch themes), and live-reloads on save (`w`).

> [!NOTE]
> Local images in Markdown resolve relative to the `.md` file directory and render as crisp pixels via **Kitty Graphics Protocol** (`ratatui-image`), automatically falling back to Unicode halfblocks in non-Kitty terminals.

### Feature Checklist

- [x] Multi-file tabs (`[` / `]`, `Alt+1..9`, mouse click)
- [x] Full `stdin` piping (`cat events.jsonl | peek`) via `/dev/tty`
- [x] Live reload via `notify` preserving scroll position
- [x] Inline Kitty Graphics Protocol images + modal inspector (`i`)
- [x] Syntax-highlighted code blocks via `syntect` (`y` to copy)
- [ ] Enjoying blazing-fast terminal previews every day

### Supported Formats & Capabilities

| Format | Viewer Mode | Key Highlights | Avg Startup |
| :--- | :---: | :--- | ---: |
| Markdown (`.md`) | Rich Document | Headings, tables, callouts, ToC, Kitty images | 3.2 ms |
| CSV / TSV | Virtualized Grid | Auto-delimiter, sort (`s`/`S`), filter (`f`), stats (`i`) | 4.8 ms |
| JSON / JSONL | Collapsible Tree | Guide lines, JSONPath (`p`), deep search (`/`), raw (`r`) | 2.9 ms |
| YAML / TOML | Collapsible Tree | Preserves key order, depth folding (`1..9`), copy (`y`) | 3.5 ms |

> [!IMPORTANT]
> When running over SSH or inside Wayland, pressing `y` or `p` tries `wl-copy` first and seamlessly falls back to **OSC 52**, which Kitty supports natively.

## Syntax-Highlighted Code Blocks

### Rust — Zero-Copy Streaming

```rust
use std::path::Path;
use peek::format::Format;

pub fn inspect(path: &Path, body: &str) -> &'static str {
    let format = Format::detect(Some(path), body);
    println!("Detected format: {} ({} bytes)", format.label(), body.len());
    format.label()
}
```

### TypeScript — Typed Filter Pipeline

```typescript
interface SaleRecord {
  orderId: string;
  region: "EU" | "NA" | "APAC";
  amount: number;
  status: "completed" | "pending" | "refunded";
}

export function highValueOrders(rows: SaleRecord[], minAmount = 500): SaleRecord[] {
  return rows
    .filter((r) => r.status === "completed" && r.amount >= minAmount)
    .sort((a, b) => b.amount - a.amount);
}
```

### SQL — Revenue Rollup

```sql
SELECT
    region,
    COUNT(*) AS orders,
    ROUND(AVG(amount), 2) AS avg_ticket,
    SUM(amount) AS total_revenue
FROM sales
WHERE status = 'completed' AND amount > 500
GROUP BY region
ORDER BY total_revenue DESC;
```

## Callouts & Blockquotes

> "Good tools get out of your way and let you see the data clearly."
> — Terminal Craftsmanship Principles

> [!WARNING]
> Very large CSV files (50,000+ rows) remain responsive thanks to virtualized row rendering, though complex regex filters still scan all rows in memory.

> [!CAUTION]
> Always double-check production YAML/TOML secrets before sharing screenshots or yanking subtrees to your system clipboard.

---

#### Deep Hierarchy Check (H4)

1. Navigate sections rapidly with `Tab` → `j`/`k` → `Enter`.
2. Search anywhere in the document with `/`, then jump with `n` / `N`.
   - Nested bullet item level 1
     - Nested bullet item level 2
3. Learn more about [Kitty Graphics Protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/).

##### Minor Note (H5)

Inline badges like `cargo build --release`, `wl-copy`, and `peek --completions fish` stay crisp across all four themes.

###### Colophon (H6)

Built with Rust, Ratatui, Pulldown-CMark, Syntect, and `ratatui-image`.
