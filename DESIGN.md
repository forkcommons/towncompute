---
name: TownCompute
description: A town's own sign system, porcelain-enamel plates on a galvanised post, pointing the way to running AI yourself.
colors:
  civic-green: "#0b5d3b"
  civic-green-deep: "#08472d"
  service-blue: "#1f4e9c"
  caution-amber: "#f2b705"
  park-brown: "#6b4423"
  night-green: "#0e2119"
  sign-ink: "#13261d"
  enamel-white: "#ffffff"
  paper: "#f7f8f4"
  concrete: "#d9dcd3"
  galvanised-post: "#9aa19b"
  bracket-strap: "#6b726c"
  on-green-soft: "#d9e8df"
  on-blue-soft: "#dbe5f5"
  on-brown-soft: "#f1e7db"
typography:
  display:
    fontFamily: "Overpass, system-ui, sans-serif"
    fontSize: "clamp(2.5rem, 4.7vw, 4.4rem)"
    fontWeight: 900
    lineHeight: 0.96
    letterSpacing: "-0.03em"
  headline:
    fontFamily: "Overpass, system-ui, sans-serif"
    fontSize: "clamp(1.6rem, 2.7vw, 2.2rem)"
    fontWeight: 900
    lineHeight: 1.1
    letterSpacing: "-0.01em"
  title:
    fontFamily: "Overpass, system-ui, sans-serif"
    fontSize: "20px"
    fontWeight: 900
    lineHeight: 1.25
  body:
    fontFamily: "Overpass, system-ui, sans-serif"
    fontSize: "17px"
    fontWeight: 400
    lineHeight: 1.55
  body-plate:
    fontFamily: "Overpass, system-ui, sans-serif"
    fontSize: "15.5px"
    fontWeight: 400
    lineHeight: 1.5
  label:
    fontFamily: "Overpass, system-ui, sans-serif"
    fontSize: "16px"
    fontWeight: 800
    lineHeight: 1.15
  plate-legend:
    fontFamily: "Overpass, system-ui, sans-serif"
    fontSize: "20px"
    fontWeight: 900
    lineHeight: 1
    letterSpacing: "0.13em"
  code:
    fontFamily: "ui-monospace, Cascadia Mono, Consolas, monospace"
    fontSize: "13px"
    fontWeight: 700
rounded:
  tag: "6px"
  control: "11px"
  card: "16px"
  sign: "20px"
spacing:
  xs: "12px"
  sm: "16px"
  md: "20px"
  lg: "26px"
  section: "64px"
components:
  plate:
    backgroundColor: "{colors.civic-green}"
    textColor: "{colors.enamel-white}"
    rounded: "{rounded.card}"
  plate-blue:
    backgroundColor: "{colors.service-blue}"
    textColor: "{colors.enamel-white}"
    rounded: "{rounded.card}"
  plate-amber:
    backgroundColor: "{colors.caution-amber}"
    textColor: "{colors.sign-ink}"
    rounded: "{rounded.card}"
  plate-brown:
    backgroundColor: "{colors.park-brown}"
    textColor: "{colors.enamel-white}"
    rounded: "{rounded.card}"
  plate-dark:
    backgroundColor: "{colors.night-green}"
    textColor: "{colors.enamel-white}"
    rounded: "{rounded.sign}"
  button-primary:
    backgroundColor: "{colors.civic-green}"
    textColor: "{colors.enamel-white}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "13px 22px"
  button-paper:
    backgroundColor: "{colors.enamel-white}"
    textColor: "{colors.civic-green}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "13px 22px"
  button-paper-hover:
    textColor: "{colors.civic-green-deep}"
  button-ghost:
    textColor: "{colors.enamel-white}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "13px 22px"
  arrow-plate:
    backgroundColor: "{colors.civic-green}"
    textColor: "{colors.enamel-white}"
    height: "66px"
  step-marker:
    backgroundColor: "{colors.caution-amber}"
    textColor: "{colors.sign-ink}"
    size: "40px"
---

# Design System: TownCompute

## Overview

**Creative North Star: "The Town Sign System"**

The page is a town's own sign system: porcelain-enamel plates on a galvanised post, pointing the way to running AI yourself. A plate is solid colour, with rounded corners, an inset white line and a soft shadow as if it hangs a little off the wall. The ground behind is pale concrete, the post runs the full height of the page, and flat grey straps join the main plates to it. Lettering is highway style (Overpass), heavy and tight on headings, plain and open in running text.

Colour tells the visitor what kind of sign they are reading, so limits are posted as plainly as services. The system rejects the dark-SaaS hero with a glowing screenshot, and it puts no eyebrow kicker over the headline.

**Key Characteristics:**
- Enamel plates with an inset white line, not borderless cards.
- A strict colour code: each plate colour has one meaning.
- One post and its straps organise the page down the left side.
- One entrance motion: the hero arrow plates slide out.
- Light scheme only; night green is a plate colour, not a theme.

## Colors

Saturated road-sign enamels on pale concrete.

### Primary
- **Civic Green** (`civic-green`, #0b5d3b): the path. Headline plate, section blades, download plates and arrows, steps, final call to action, buttons and text links on the ground.
- **Civic Green Deep** (`civic-green-deep`, #08472d): link hover only.

### Secondary
- **Service Blue** (`service-blue`, #1f4e9c): services and what you get. Services plate, architecture and feature boards, security facts, "Working today", screenshot captions, diagram boxes.

### Tertiary
- **Caution Amber** (`caution-amber`, #f2b705): caution. Always carries Sign Ink, never white.
- **Park Brown** (`park-brown`, #6b4423): credit and history. The LUCID plate and the design-credit plate.
- **Night Green** (`night-green`, #0e2119): the footer plate, screenshot frames and command blocks.

### Neutral
- **Concrete** (`concrete`, #d9dcd3): the page ground, weathered by two soft radial washes and a faint horizontal seam every 160px.
- **Sign Ink** (`sign-ink`, #13261d): text on concrete, paper and amber; the dark half of the focus ring.
- **Enamel White** (`enamel-white`, #ffffff): lettering and the inset line on dark plates; the paper button.
- **Paper** (`paper`, #f7f8f4): FAQ rows and the diagram panel.
- **Galvanised Post** (`galvanised-post`, #9aa19b) and **Bracket Strap** (`bracket-strap`, #6b726c): post and straps only.
- **Soft On-Plate Tints** (`on-green-soft` #d9e8df, `on-blue-soft` #dbe5f5, `on-brown-soft` #f1e7db): secondary text on the matching plate (green tint also on the dark footer).

### Named Rules

**The Colour Code Rule.** A plate's colour states its kind: green is the path, blue is a service, amber is caution, brown is credit and history, night green is the footer and frames. Never pick a plate colour for decoration or variety.

**The Amber Marker Rule.** Every amber plate is a caution. In small doses amber is also the "you are here" marker: focus ring, text selection, skip link, step numbers and the open FAQ row.

## Typography

**Display / Body Font:** Overpass, self-hosted variable 100 to 900 (with system-ui, sans-serif).
**Code Font:** ui-monospace, Cascadia Mono, Consolas, for file names and commands only.

**Character:** One highway-lettering family does everything. Weight 900 makes a sign; 400 to 600 makes a sentence.

### Hierarchy
- **Display** (900, `clamp(2.5rem, 4.7vw, 4.4rem)`, 0.96, -0.03em): the hero headline plate.
- **Headline** (900, `clamp(1.6rem, 2.7vw, 2.2rem)`, 1.1, -0.01em): section blades. The closing sign steps up to `clamp(1.9rem, 3.8vw, 3rem)`.
- **Title** (900, 20px, 1.25): headings inside plates.
- **Body** (400, 17px, 1.55; 16px at 720px and below): text on concrete, measure about 68ch.
- **Plate body** (400, 15.5px, 1.5): text inside plates and lists; 600 to 700 on amber.
- **Label** (800, 16px, 1.15): buttons. Navigation uses 800 at 14.5px.
- **Plate legend** (900, 20px, uppercase, 0.11em to 0.13em, ruled underneath): the own title of the Services and Caution plates. The footer column headings are a 13px form of it.

Version numbers, dates and step numbers use tabular figures.

## Layout

A single column capped at 1320px, with 56px left padding that leaves room for the post and 24px on the right. The post sits at a fixed offset left of centre on wide screens, moves to the left edge at 1320px and narrows again at 720px; the left padding shrinks with it (34px, then 24px).

Sections open with 64px (48px on phones): a blade heading, one sentence under it, then plates. The hero is a 744:480 two-column grid with a 40px gap, headline and download arrows left, Services and Caution right. Plate grids run two or three columns with 16px to 26px gaps and collapse to one.

Breakpoints: 1320px (post moves, header button hides), 1020px (hero and split sections stack), 900px (navigation wraps, download plates stack), 720px (phone: one column, vertical diagram, arrow notes drop to a second line).

## Elevation & Depth

Plates are lifted; the hardware holding them is flat. Depth comes from soft, green-tinted ambient shadows under each plate. The post and straps have only a thin inset shade.

### Shadow Vocabulary
- **Plate** (`box-shadow: 0 14px 28px rgba(19, 38, 29, .20), 0 4px 8px rgba(19, 38, 29, .14)`): large plates, button hover, open FAQ row, screenshot frames.
- **Small plate** (`box-shadow: 0 8px 16px rgba(19, 38, 29, .18), 0 2px 4px rgba(19, 38, 29, .12)`): buttons, blades, captions, FAQ rows, skip link.
- **Arrow** (`filter: drop-shadow(0 6px 8px rgba(19, 38, 29, .22)) drop-shadow(0 2px 2px rgba(19, 38, 29, .16))`): the clipped arrow plates, which a box shadow cannot follow.

### Named Rules

**The Enamel Line Rule.** A plate's edge is built from inset shadows: a rim of its own colour, then a white line at 92% (5px and 8px on large plates, 4px and 7px on blades, 3px and 5px on captions, 4px and 6px on buttons), then the outer shadow. On paper surfaces the line is coloured: green, or amber when an FAQ row is open.

## Shapes

Rounded rectangles throughout. Small tags and stamps use 6px, buttons and captions 11px, plates around 16px, and the big footer and closing signs 20px. The one non-rectangle is the direction arrow: a clipped pointed plate with chamfered back corners and a 4px white border. List bullets are small squares turned 45 degrees. The post is a flat grey pole with a cap and a lighter centre stripe.

## Components

### Buttons
Small enamel plates you can press.
- **Primary:** green, white 800 label, 11px radius, 13px 22px padding, inset white line.
- **Paper:** white with green text, for use on coloured plates.
- **Ghost:** 12% white fill with a 2px white line at 75%, for a second action on a coloured plate.
- **Hover:** rises 1px and takes the larger shadow (ghost rises too, and brightens its fill and line), 140ms ease.
- **Focus:** 3px amber outline, 5px offset, over a 5px ink ring; the plate's inset lines stay. Links inside an amber plate take an ink outline instead.

### Enamel Plates
The container for nearly everything. Colour variants follow the Colour Code Rule. Internal rules are 1px lines (2px under a plate title) in white at 34%, or ink at 32% on amber. Padding runs from 20px on fact plates to 40px on the footer and closing sign. Links in plate text take the plate's text colour and stay underlined; footer link lists underline on hover.

### Section Blades
Every section heading is its own street-name blade: inline plate, 12px radius, 13px 26px 14px padding, headline type. Green by default, amber for the limits section.

### Direction Arrows
The signature component: full-width green arrow plates, one per operating system, each a direct download link with name, short note and "Download". Hover moves 4px to the right. On load they slide out from the left in turn (500ms, `cubic-bezier(.16, 1, .3, 1)`, staggered 120ms), and not at all under reduced motion.

### Post and Straps
A decorative pole down the left side. Main plates reach it with flat 11px straps, hidden on plates that do not sit against the post.

### Route Steps
Green step plates with a round amber number, joined by a 4px green line.

### FAQ Rows
Paper rows with a green enamel line. Open, the line and the summary turn amber and the chevron flips.

### Navigation
The brand is a small green plate. Links are plain ink, 800, turning green with an underline on hover; a version tag in a green outline sits beside the brand.

## Do's and Don'ts

### Do:
- **Do** pick a plate's colour by its meaning: green path, blue service, amber caution, brown credit, night green footer and frames.
- **Do** put Sign Ink on amber and white on green, blue, brown and night green.
- **Do** give every plate its inset line and a soft shadow.
- **Do** post limits on amber plates as plainly as services.
- **Do** keep the amber-over-ink double focus ring, switching the outline to ink inside amber plates.
- **Do** switch off the arrow slide and hover transitions under reduced motion.

### Don't:
- **Don't** build a dark-SaaS hero with a glowing screenshot.
- **Don't** put an eyebrow kicker over a headline or blade; a plate legend is the title of its own plate, not a line above another title.
- **Don't** put white text on amber.
- **Don't** use amber as a decorative plate colour.
- **Don't** add further entrance animations; the arrows are the one load motion.
