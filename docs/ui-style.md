# Main window UI rules

Rules for the main window (`body[data-route="main"]`), collected from design reviews. New views and changes follow them; a change that breaks one says why.

## Color

- Use the palette vars only (`--bg --elev --text --strong --muted --border --hover --accent --on-accent --accent-hover --panel --panel-detail --input --selected-row --ok --critical --info --border-1..4`). The light theme overrides them, so literal colors break it.
- `--accent` (amber) marks selection, "new" and the open item. `--critical` is failures only, `--ok` successes only.
- Borders: `--border-2` for boxes, `--border-3` for dividers inside a box or form.

## Page frame

- Every view has 20px 24px padding (`box-sizing: border-box`). Nothing touches the window edges.
- One header per section: `.page-head` (renders `# name`) inside a `.section-head` row (min-height 32px, vertically centered, actions on the right). No wrapper headers above sections (no `# general`), and no subheader levels.
- Headers carry a name and actions only. No counts or status summaries (`[3] 2 on - 1 off`).
- A section is its header, then its content in a `.settings-box` (16px padding, 1px `--border-2`, 4px radius). Sections in one view share the same left edge.
- Cap content width: settings 1080px, forms 1100px. Don't let a form use the full window width.

## Spacing

- Scale: 4, 8, 12, 16, 20, 24px. 8px between related controls, 12px between cards, 18-20px between sections.
- Cards: 14px 16px padding.
- Form subsections: a 1px `--border-3` divider with 18px above and below. Every distinct group (working dir, environment, flags, limits) gets its own subsection.
- Leave space under the last control of a group (a checkbox list or an add button) before the next divider.

## Buttons and controls

- Everything clickable has `cursor: pointer`, including `<summary>`, chips and icon buttons. Non-clickable rows have no hover highlight.
- Buttons size to their label (`align-self: flex-start` in column layouts). Never stretch them across the row.
- Kinds: `.btn` for the main action, `.btn-ghost` for secondary actions, `.btn-ghost.btn-muted` for cancel.
- Form footer: the main action at bottom left, cancel at bottom right, status text such as `needs: x, y` vertically centered between them.
- One action per thing. If the title is a link, don't add an `open` button next to it.
- Labels are plain lowercase words: `range`, not `range...`.
- Choose one of N: a radio group (`role="radiogroup"`, buttons with `role="radio"` and `aria-checked`) of side-by-side buttons. Not tabs and not a dropdown.
- Switch between two views of the same thing (form or toml): an icon switch at the top right of the component, not a text link.
- A button that expands or collapses shows a caret (`▸` closed, `▾` open, `aria-hidden`).
- Long option lists: show the top 10 as chips, then an `all types` style toggle that opens a filterable list.
- Path fields: a text input plus a `browse` button that opens the native picker.

## Lists and tables

- Grouped rows: the open group gets `--panel-detail` with an inset 2px `--accent` bar. Its children are indented 28px with an inset 2px `--border-3` guide, so it is clear what belongs to what.
- Side panes scroll on their own (`overflow-y: auto; min-height: 0`), with a sticky title (`top: 0`, panel background, bottom border).
- Build grid templates as explicit strings. `repeat(0, ...)` is invalid CSS and drops the whole template.
- Status glyphs carry a `title` that says why (for example `killed by signal`).

## Text and data

- Relative time: `now`, `5m ago`, `3h ago`, `1d ago`. Never `yesterday`.
- Secrets (env values, tokens) are visible only while they are typed. After commit they show masked (`••••••••`) and need an explicit edit to change; an empty edit keeps the old value. Previews mask them too.
- Labels on every input group. Don't rely on placeholders for meaning.
- Copy is terse. No em dashes.

## Loading and motion

- Delay loading indicators by 200ms so fast loads don't flash.
- Don't let rows pop in or shift when something expands; reserve the space or render in place.

## Keyboard and focus

- Escape closes the innermost open thing first (picker, then editor).
- After a pick or a submit, focus goes somewhere sensible (back to the filter, the next field), never to the page body.
- Decorative glyphs are `aria-hidden`. Icon-only buttons have an `aria-label`.
