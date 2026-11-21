---
name: Earph
description: An inspectable, local-first audio renderer, presented as a certificate of signal-path inspection.
colors:
  field: "#16302b"
  field-deep: "#0f231f"
  paper: "#f4f6f3"
  paper-shade: "#e8ede8"
  ink: "#16302b"
  ink-soft: "#3d5a52"
  seal: "#2f7d5b"
  seal-deep: "#1f5c42"
  rule: "#c9d3cc"
  stamp-qualified: "#2f7d5b"
  stamp-implemented: "#24506f"
  stamp-spike: "#8a5a12"
  stamp-not-yet: "#8b2f3c"
  field-label-ink: "#b9cdc4"
  field-comment-ink: "#9fbcb0"
  paper-hover: "#d6e3dc"
typography:
  display:
    fontFamily: "Bodoni Moda, Didot, Georgia, serif"
    fontSize: "clamp(76px, 14vw, 96px)"
    fontWeight: 800
    lineHeight: 0.9
    letterSpacing: "-0.02em"
  headline:
    fontFamily: "Bodoni Moda, Didot, Georgia, serif"
    fontSize: "clamp(30px, 4vw, 44px)"
    fontWeight: 700
    lineHeight: 1.1
    letterSpacing: "-0.01em"
  title:
    fontFamily: "Bodoni Moda, Didot, Georgia, serif"
    fontSize: "21px"
    fontWeight: 700
    lineHeight: 1.15
  title-answer:
    fontFamily: "Bodoni Moda, Didot, Georgia, serif"
    fontSize: "clamp(19px, 2vw, 22px)"
    fontWeight: 500
    lineHeight: 1.3
  signature:
    fontFamily: "Bodoni Moda, Didot, Georgia, serif"
    fontSize: "26px"
    fontWeight: 500
    lineHeight: "44px"
  lead:
    fontFamily: "Public Sans, system-ui, sans-serif"
    fontSize: "clamp(19px, 2.2vw, 24px)"
    fontWeight: 400
    lineHeight: 1.4
  body:
    fontFamily: "Public Sans, system-ui, sans-serif"
    fontSize: "17px"
    fontWeight: 400
    lineHeight: 1.6
    fontFeature: "\"tnum\" 1"
  label:
    fontFamily: "Public Sans, system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 600
    lineHeight: 1.4
    letterSpacing: "0.08em"
  stamp:
    fontFamily: "Public Sans, system-ui, sans-serif"
    fontSize: "12.5px"
    fontWeight: 800
    lineHeight: 1
    letterSpacing: "0.12em"
  mono:
    fontFamily: "JetBrains Mono, ui-monospace, monospace"
    fontSize: "13.5px"
    fontWeight: 400
    lineHeight: 1.5
rounded:
  none: "0px"
  stamp: "3px"
  seal: "50%"
spacing:
  band: "24px"
  cell: "16px"
  gutter: "clamp(16px, 4vw, 56px)"
  section: "clamp(48px, 7vw, 88px)"
  column-gap: "48px"
components:
  seal:
    backgroundColor: "{colors.seal}"
    textColor: "{colors.paper}"
    rounded: "{rounded.seal}"
    size: "clamp(168px, 20vw, 216px)"
  stamp-qualified:
    textColor: "{colors.stamp-qualified}"
    typography: "{typography.stamp}"
    rounded: "{rounded.stamp}"
    padding: "6px 8px 5px"
  stamp-implemented:
    textColor: "{colors.stamp-implemented}"
    typography: "{typography.stamp}"
    rounded: "{rounded.stamp}"
    padding: "6px 8px 5px"
  stamp-spike:
    textColor: "{colors.stamp-spike}"
    typography: "{typography.stamp}"
    rounded: "{rounded.stamp}"
    padding: "6px 8px 5px"
  stamp-not-yet:
    textColor: "{colors.stamp-not-yet}"
    typography: "{typography.stamp}"
    rounded: "{rounded.stamp}"
    padding: "6px 8px 5px"
  button-copy:
    backgroundColor: "{colors.paper}"
    textColor: "{colors.field}"
    rounded: "{rounded.stamp}"
    padding: "8px 12px"
  button-copy-hover:
    backgroundColor: "{colors.paper-hover}"
  chain-stage:
    backgroundColor: "{colors.paper}"
    textColor: "{colors.ink}"
    typography: "{typography.title}"
    padding: "16px 16px 18px"
  chain-stage-active:
    backgroundColor: "{colors.paper-shade}"
  procedure-panel:
    backgroundColor: "{colors.field}"
    textColor: "{colors.paper}"
    typography: "{typography.mono}"
    rounded: "{rounded.none}"
    padding: "16px 14px 18px"
---

# Design System: Earph

## Overview

**Creative North Star: "The Calibration Certificate"**

Every surface is a certificate of inspection. A pale cool paper sheet sits inside an engraved guilloche band, set on a full field of banknote green that carries its own fine guilloche tile. The sheet reads like an official form: a document header strip, ruled fields, a results table, numbered conditions, and a signature block. Claims are stamped, not decorated. Status words are pressed in rubber-stamp ink, and the unknown is printed as plainly as the known.

Density is that of a form, not a brochure. Content sits in ruled rows and columns with hairline rules (1px) and heavier ink rules (2px) that open each field group. Ornament comes only from engraving: the four-sided band, a faint rosette watermark behind the first viewport, and the flat engraved seal that serves as the primary action. The world rejects the dark crate homepage with a gradient hero and a feature-card grid.

**Key Characteristics:**
- Paper sheet inside a guilloche band, on a guilloche banknote field.
- High-contrast engraved serif for titles; plain public-form grotesk for fields; mono only for commands, paths and condition numbers.
- Status as inked rubber stamps in four inks, slightly rotated, multiplied into the paper.
- Square, ruled form geometry; the only circle is the seal.
- One lift: the certificate off the field. Everything on the sheet is printed flat.

## Colors

A two-green banknote palette with one sealing accent and four status inks, all printed on one cool paper.

### Primary
- **Sealing Green** (seal): the seal's solid disc, focus rings, selection, and the scrollbar thumb. It is the only solid accent fill on the page.
- **Deep Seal Green** (seal-deep): link color, the seal's beaded edge, condition and stage numbers, and the signature-line script.

### Neutral
- **Banknote Green** (field): the full-page field behind the certificate, and the inverted procedure panel. It shares its value with Ink.
- **Vault Green** (field-deep): scrollbar track and the darkest field shade.
- **Certificate Paper** (paper): the sheet, and the seal's lettering.
- **Paper Shade** (paper-shade): the hover and pressed wash on chain stages.
- **Ink** (ink): text, heavy field rules (2px), and the 1px sheet and chain borders.
- **Soft Ink** (ink-soft): ledes, field labels, item notes, and the colophon.
- **Rule Gray** (rule): hairline row and column rules, and the double inner frame. Never text.
- **Panel Label Ink** (field-label-ink) and **Panel Comment Ink** (field-comment-ink): label and comment text inside the green procedure panel only.
- **Paper Hover** (paper-hover): hover fill of the paper button on the green panel.

### Status Inks
- **Qualified** (stamp-qualified): evidence-backed qualification. Same hue as Sealing Green.
- **Implemented** (stamp-implemented): ink blue for work that exists on main.
- **Spike** (stamp-spike): ochre for exploratory spikes.
- **Not Yet** (stamp-not-yet): oxblood for unfinished work, the UNKNOWN stage, and the crosses on stated limits.

### Named Rules
**The Paper on Banknote Rule.** Content lives on paper inside the engraved band. The green field carries no content, except the inverted procedure panel that holds runnable commands.

**The Status Ink Rule.** The four stamp inks mean status and nothing else. Oxblood also marks the unknown and the refused, because both are statements of what Earph cannot claim.

**The One Seal Rule.** Sealing Green appears as a solid fill once per surface: the seal that carries the primary action.

## Typography

**Display Font:** Bodoni Moda (with Didot, Georgia)
**Body Font:** Public Sans (with system-ui)
**Label/Mono Font:** JetBrains Mono (with ui-monospace)

**Character:** An engraved Didone for the certificate's titles and answers, against a plain government-form grotesk for every field. Fonts are self-hosted from site/fonts with latin and latin-ext subsets. Body numerals are tabular throughout.

### Hierarchy
- **Display** (800, clamp(76px, 14vw, 96px), 0.9): the product name only, once.
- **Headline** (700, clamp(30px, 4vw, 44px), 1.1): section titles, balanced wrap.
- **Title** (700, 21px, 1.15): signal-path stage names.
- **Title Answer** (500, clamp(19px, 2vw, 22px), 1.3): the serif answers in the scope field.
- **Signature** (italic 500, 26px on a 44px line): values written on signature lines.
- **Lead** (400, clamp(19px, 2.2vw, 24px), 1.4): the one-sentence item description, max 34ch.
- **Body** (400, 17px, 1.6; 16px under 620px): running text; ledes cap at 64ch.
- **Label** (600, 12px, 0.08em, uppercase): document header, field labels, table column heads, panel headers.
- **Stamp** (800, 12.5px, 0.12em, uppercase): status stamps only.
- **Mono** (400, 13.5px, 1.5; 1.75 in the procedure panel): commands, repo paths, evidence links, and condition numbers (600, 13px).

### Named Rules
**The Three Hands Rule.** Serif speaks for the certificate, grotesk fills the form, and mono quotes the machine. Mono never sets prose.

**The Field Label Rule.** Uppercase tracked labels name a field, a column, or the document header strip. They never sit alone above a headline as a kicker.

## Layout

The certificate is a single centered sheet (max 1120px) with a 24px guilloche band on all four sides and a margin of clamp(16px, 4vw, 56px) on the field. Inside, the sheet pads clamp(28px, 5vw, 64px) vertically and the gutter horizontally. A double rule-gray frame (4px double) sits 10px inside the sheet's 1px ink border.

The first viewport is a two-column title block: name and item description left, seal and "Read the spec" right. Below it the scope field is a four-column ruled row: an 11rem label cell and three answer cells. Sections stack with clamp(48px, 7vw, 88px) between them. Content grids are ruled rather than gapped: the results table, the six-stage chain, the two-column conditions list, and two-column limits and procedure (48px gap).

At 900px the scope stacks, the chain becomes three columns, and conditions, limits and procedure go single-column. At 620px the band shrinks to 14px, the seal drops to 136px beside its link, the chain goes single-column, and the results table reflows into stacked rows.

## Elevation & Depth

The system is printed flat. One soft, two-layer shadow lifts the certificate off the green field. Nothing on the sheet casts a shadow. Depth on the sheet comes from rule weight, the faint rosette watermark (16% opacity), and stamp ink multiplied into the paper.

### Shadow Vocabulary
- **Certificate lift** (`box-shadow: 0 2px 4px rgb(0 0 0 / 0.25), 0 24px 60px -12px rgb(0 0 0 / 0.55)`): the certificate on the field only.
- **Seal ink edge** (`filter: drop-shadow(0 1px 1px rgb(0 0 0 / 0.3))`): a 1px ink edge on the engraved seal, not a lift.
- **Stamp inner ring** (`box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor 35%, transparent)`): the double-struck edge of a rubber stamp.

### Named Rules
**The One Lift Rule.** Only the certificate leaves the field. On the sheet, separate things with rules, not shadows.

## Shapes

Form geometry is square. Fields, tables, the chain, and the procedure panel have square corners and ink or rule borders. A 3px radius belongs only to small inked objects: stamps and the paper button. The seal is the one circle, with a beaded outer edge, two pairs of hairline engraved rings, and lettering set on a ring path. Chain stages join with a small square arrowhead (12px, rotated 45 degrees) cut into the border between stages. Stated limits carry a drawn 18px cross in oxblood.

## Components

### Seal (primary action)
A flat engraved seal, not a button. A solid Sealing Green disc with a beaded Deep Seal Green edge, a guilloche rosette clipped into its core at 32% opacity, and paper hairline rings. "VIEW SOURCE · GITHUB" runs around the ring in label grotesk (700, 12.5, wide tracking); "Earph" in display serif and a drawn arrow sit in the center. Hover rotates it -6 degrees and scales to 1.03 over 220ms on cubic-bezier(0.16, 1, 0.3, 1); press scales to 0.97. Focus draws a circular ring 6px out. Use it for one primary action per surface.

### Status Stamps
Uppercase stamp type in a 2px border of the same ink, 3px radius, rotated between -3 and 2.5 degrees per status, multiplied into the paper. Not Yet uses a heavier 2.5px border. The same Not Yet stamp prints UNKNOWN on the DAC-internals stage. When the results table enters view, the stamps press once: they fall from 1.35 scale, -8 degrees and a 1.5px blur over 520ms, staggered 70ms per row. Reduced motion shows them in place.

### Results Table
Three columns: item, status, evidence. Column heads use the label style above a 2px ink rule; rows divide with hairline rules. The item cell pairs a 600-weight name with a soft-ink note. Evidence links set in mono, soft ink, turning Deep Seal Green on hover.

### Signal-Path Chain and Conditions
The signature interaction. Six stages sit in a 1px ink-bordered ruled row, each a button with a mono number, a serif stage name, and a soft-ink description. Hover, focus or press washes the stage in Paper Shade and lights its numbered condition below with a Sealing Green wash fading out by 80%. A click pins the condition (aria-pressed). The unknown stage carries an oxblood 45-degree hatch and an oxblood stage name.

### Procedure Panel
The one inverted surface: Banknote Green with a 1px ink border, a label header with a hairline paper rule, and mono commands on a 1.75 line height. The paper copy button (600, 13px, 3px radius) hovers to Paper Hover and falls back to selecting the text when the clipboard is blocked.

### Links
Deep Seal Green with a 1px underline offset 0.2em; hover turns them Ink with a 2px underline. Focus everywhere is a 2px Sealing Green outline offset 3px.

### Signature Block
Three signature lines, each a 1px ink line with a serif italic value in Deep Seal Green and a soft-ink caption beneath. One line stays blank for the reader who runs the procedure.

## Do's and Don'ts

### Do:
- **Do** set every surface as a paper sheet inside the 24px guilloche band on the banknote field.
- **Do** separate content with ink rules (2px to open a group, 1px for borders) and rule-gray hairlines between rows.
- **Do** state status with the four stamp inks, and print unknowns with the Not Yet ink as plainly as known results.
- **Do** keep the seal flat and engraved, and reserve it for the single primary action.
- **Do** tie signal-path stages to numbered conditions in mono Deep Seal Green.
- **Do** honor reduced motion: stamps appear in place and transitions stop.

### Don't:
- **Don't** build a dark homepage with a gradient hero and a feature-card grid.
- **Don't** place content cards on the green field; only the procedure panel inverts.
- **Don't** use stamp inks for decoration or emphasis.
- **Don't** add shadows inside the sheet; the certificate's lift is the only one.
- **Don't** round fields, tables or panels; 3px belongs to stamps and the paper button, and the circle belongs to the seal.
- **Don't** set prose in mono, or use uppercase labels as kickers above headlines.
