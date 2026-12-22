# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users
Primary: leaders at towns and cities, libraries, co-ops and nonprofits who decide whether their organization should try shared AI that it runs itself. They read the landing page to judge trust, cost control and effort before they hand it to staff.
Secondary: the technical admin (IT person) who downloads the installer and runs the hub.

## Product Purpose
TownCompute lets an organization give its members a familiar AI chat page while the AI runs on computers the organization owns or borrows. It adds sign-ins, a staff dashboard, fair monthly allowances and a receipt on every answer. Success: an organization runs a pilot on its own hardware without handing member data to a vendor.

## Positioning
Built on LUCID (Michael Sitarzewski's open-source peer-to-peer inference app). LUCID is for a person, family or friends; TownCompute adds what one organization needs. Chats stay on the organization's machines by default; routed answers carry a signed receipt; free software under AGPL-3.0-or-later.

## Operating Context
A main hub computer (Windows, Linux .deb, or Apple silicon Mac) plus optional helper computers. Members use the chat page in a browser; staff use the dashboard on the same address. Optional backup providers and private web search (SearXNG on the hub).

## Capabilities and Constraints
- Current release: 0.1.10, installers for Windows (.exe, Authenticode signed), Linux (.deb, Ubuntu 24.04 / Debian 12 x86-64), macOS (.pkg, Apple silicon, notarized). SHA256SUMS.txt for every file.
- All current facts, limits, links and the "Known limits" list on website/index.html are product truth and must be kept.
- The site is static HTML/CSS in website/, deployed by the "Landing page" GitHub Pages workflow from main.

## Brand Commitments
- Name: TownCompute. "A Fork Commons project, built on LUCID."
- Credit to LUCID and Michael Sitarzewski stays prominent.
- Voice: plain, honest, no hype. States limits openly ("Not yet done", "Known limits").
- Credit line: "Designed with ideas from the Inference Cooperative's member portal."

## Evidence on Hand
- Real product screenshots in website/img/ (sample organization "Riverton").
- No testimonials, customer logos, pricing or benchmarks exist. Do not invent any.
- One measured capacity number (load test: 72 members, slowest 5% of answers 47 s) and one published energy figure (0.525 Wh per 1,000 answer tokens), as stated on the page.

## Product Principles
1. The organization stays in control of its data and its machines.
2. Say plainly what works, what does not, and what has not been checked.
3. Fair and visible: allowances, receipts and costs anyone can check.
4. Ordinary, open, replaceable parts.

## Accessibility & Inclusion
Audience includes public bodies; aim for WCAG 2.1 AA. Chat page ships in English and Spanish (the landing page is English).
