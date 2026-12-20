---
name: ARK
description: A warm porcelain desktop workspace for text and voice conversation.
colors:
  canvas: "#f4f3ef"
  panel: "#fcfbf8"
  white: "#fff"
  text: "#1e2630"
  muted: "#585f66"
  border: "#deddd6"
  nav: "#171f2b"
  nav-text: "#f6f3ee"
  nav-muted: "#a6afbb"
  accent: "#a4381d"
  accent-hover: "#872d17"
  tint: "#f6e8e0"
  good: "#28704e"
  danger: "#923622"
typography:
  display:
    fontFamily: '"Manrope Variable", "Segoe UI", sans-serif'
    fontSize: "47px"
    fontWeight: 770
    lineHeight: 1.13
    letterSpacing: "-.039em"
  headline:
    fontFamily: '"Manrope Variable", "Segoe UI", sans-serif'
    fontSize: "35px"
    fontWeight: 780
    lineHeight: 1.15
    letterSpacing: "-.036em"
  body:
    fontFamily: '"Manrope Variable", "Segoe UI", sans-serif'
    fontSize: "14px"
  control:
    fontFamily: '"Manrope Variable", "Segoe UI", sans-serif'
    fontSize: "12px"
    fontWeight: 780
  technical:
    fontFamily: "Consolas, monospace"
rounded:
  control: "7px"
  navigation: "8px"
  surface: "10px"
  composer: "11px"
  hero: "13px"
components:
  button-primary:
    backgroundColor: "{colors.accent}"
    textColor: "#fff9f4"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "0 12px"
  button-primary-hover:
    backgroundColor: "{colors.accent-hover}"
  button-secondary:
    backgroundColor: "{colors.white}"
    textColor: "#394551"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "0 12px"
  select:
    backgroundColor: "{colors.white}"
    textColor: "{colors.text}"
    rounded: "{rounded.control}"
    padding: "7px 9px"
  navigation-item-active:
    backgroundColor: "#2b3545"
    textColor: "{colors.nav-text}"
    rounded: "{rounded.navigation}"
    padding: "0 11px"
  capability-chip:
    backgroundColor: "#eaeae4"
    textColor: "#45515a"
    rounded: "4px"
    padding: "2px 6px"
  settings-surface:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.surface}"
  composer:
    backgroundColor: "{colors.white}"
    textColor: "{colors.text}"
    rounded: "{rounded.composer}"
    padding: "9px"
---

# Design System: ARK

## Overview

**Creative North Star** — An instrument for thinking and talking

ARK is a calm desktop workspace for conversation. Warm porcelain gives reading and writing room to breathe. Midnight blue frames navigation and the welcome image, while burnt orange gives actions and live voice states a clear visual signal.

The optical aperture is the signature. The welcome view pairs a single titanium, dark-glass, and orange aperture with a prompt to start working. Once a thread begins, the reply and composer take over. Settings and Activity use quiet, ruled rows.

**Key characteristics**

- Warm work surfaces framed by a midnight-blue rail.
- Compact Manrope controls and readable conversation text.
- An optical aperture in the welcome view and a visible live audio meter.

## Colors

### Primary

- Burnt orange (`accent`) identifies primary actions, checked switches, sliders, focus on light surfaces, and audio state. `accent-hover` deepens the primary action on hover. The pale clay `tint` supports suggestion hover and Activity icon wells.

### Status

- Green (`good`) marks confirmed success, including installed voice packs. Brick (`danger`) is the text color for error notices. Connection dots vary by state and use a lighter green against the rail.

### Neutral

- `canvas` is the warm workspace background. `panel` covers the top bar, prompt shortcuts, and ruled settings and Activity groups. White is used for controls and the composer.
- `text` is the default ink, `muted` supports descriptions and metadata, and `border` defines groups and divides rows. `nav`, `nav-text`, and `nav-muted` form the rail palette.

## Typography

Manrope Variable is bundled locally. Segoe UI and sans-serif are its fallbacks. Use Consolas for code, endpoints, and technical paths.

- Welcome display uses 47px at weight 770, line height 1.13, and tight tracking. It scales to 53px on wide desktops, 41px at 1000px and below, and 32px at 620px and below.
- Settings and Activity titles use 35px at weight 780, with 30px on compact layouts. The top bar uses 15px at weight 800 and section labels use 14px at weight 800.
- Body copy starts at 14px. Conversation text uses 1.65 line height with a 72ch measure. Controls, metadata, and nav labels generally range from 11px to 13px. Playback values and timestamps use tabular numerals.

## Layout

The viewport is a fixed-height two-column shell with a 210px rail and a 66px top bar. The conversation thread scrolls above its composer. Intelligence, Voice, and Activity each scroll within the workspace below the top bar. The thread and workspace panels use thin scrollbars.

Conversation and settings use centered columns with 33px side gutters and maximum widths of 1000px and 970px respectively. The opening uses an 18px gap above three suggestion buttons. Settings use section spacing around 24px, typically with 12px row gaps. Voice uses two unequal columns with a 16px gutter until the 800px breakpoint.

| Condition | Layout |
| --- | --- |
| At least 1440px wide | The hero grows to at least 350px. |
| At most 1000px wide | The rail narrows to 176px and content gutters to 21px. |
| At most 800px wide | The rail becomes 62px wide with icon navigation. Voice stacks. |
| At most 620px wide | Content gutters narrow to 14px. The top bar, hero, and suggestion buttons compact. Suggestions and settings data stack in single columns. |
| At most 420px wide | Navigation moves into a 51px bottom row. |
| At most 680px high and at least 621px wide | The opening uses a 242px minimum hero height and tighter top spacing. |

## Elevation & Depth

Porcelain over the warm canvas and 1px hairlines establish depth across routine UI. The white composer has the workspace shadow (`0 4px 12px #252a3510`). The welcome image uses a dark horizontal gradient over the aperture to keep the heading readable.

## Shapes

Controls use 7px corners, navigation and suggestions 8px, settings and Activity groups 10px, the composer 11px, and the clipped welcome hero 13px. Capability chips are compact with 4px corners. Switches and status dots are rounded. The user turn has a 2px lower-right corner for direction.

## Components

### Actions and navigation

Primary and secondary buttons are at least 37px high with 12px horizontal padding. Primary uses burnt orange and darkens on hover. Secondary uses white and develops a neutral hover fill. Both darken on press and disabled buttons reduce opacity to 49%. Keyboard focus uses a 2px outline with a 3px offset, switching to light orange on the rail. The current navigation item uses a slate surface, visible border, bright label, and orange icon. The outlined model chip ellipsizes long names. Its arrow leads to Intelligence, where the chip displays the active model as a label.

### Conversation and voice

The composer pairs an automatically growing 50–145px textarea with Dictate and Send at its lower edge. Its border warms on focus, and runtime status and keyboard hints sit beneath it. User turns align right in a pale bubble. ARK replies align left on the canvas with an orange author marker and a hairline below. The read-aloud action follows the latest reply. Error notices use brick text on pale orange. The listening and speaking meter has five bars that follow live audio, holding still under reduced motion.

### Settings and Activity

Settings panels group related controls under concise headings. White selects and inputs have 37px minimum height. Switches use a 34 × 20px track, with orange for on and a muted track for off. Sliders use the action color and adjacent numeric values. Small neutral chips show model capabilities. Activity rows pair a tinted 30px icon well with the event title and details, and align time at the right. The empty Activity view gives the owner a direct action to open Command Center.

### Welcome aperture

The single image is `src/assets/ark-core.jpg`. It occupies the right side while the heading and supporting copy sit to the left. At compact widths the image shifts toward the right edge as the gradient extends behind the copy. The icon-led prompt shortcuts remain actual actions beneath the image.

## Do's and Don'ts

### Do

- **Do** use burnt orange for primary actions and active voice feedback.
- **Do** keep the composer visible while the conversation thread scrolls.
- **Do** use text with status indicators when the available layout supports it.
- **Do** preserve keyboard focus visibility and the reduced-motion audio treatment.

### Don't

- **Don't** repeat welcome artwork across conversation turns or settings.
- **Don't** stack shadows on the ruled settings and Activity surfaces.
- **Don't** add decorative status badges to navigation or event rows.
