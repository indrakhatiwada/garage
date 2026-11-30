# Garage interface

## Scope
Preserve the original forest-green theme, sidebar branding, window chrome, artwork, and page identity. The user explicitly rejected a sidebar/theme redesign. The only authorized navigation change is grouping PDF tools under one expandable submenu.

## Page controls
Refine controls within existing tool pages: consistent field spacing, readable labels, well-sized segmented choices, deliberate selected states, native switches and selects, and clearly separated preview/settings areas. Avoid listing possible values in field labels. Include units on choices, and explain consequences with short supporting text.

## Tokens
Use the existing theme tokens for every surface, text, border, and state. Do not introduce a new palette. Use native 36px selects for discrete settings, an opacity slider with a percentage readout, aligned switches for booleans, and labeled inputs for numbers and text. Segmented tabs are reserved for switching workflows or preview modes. All upload surfaces use the shared 240px dropzone, identical artwork and browse affordance; only accepted-file guidance varies. Compression defaults to copies beside the source files; choosing an output folder is optional.

Images has three workflows — Compress, Edit & crop, and Remove background — switched by compact buttons in the title bar while the Images page is open; the page itself no longer carries a segmented mode card. Compress shows only the shared dropzone, preset, and primary button; format, target size, and metadata controls sit behind an Advanced expander. The background workflow shows the selected transparent cutout over a checkerboard tile and exports transparent PNG copies for every listed image; it adds no sidebar entry and no edge controls. The title bar always shows a **Check for updates** button. Its tooltip and the status text name the exact GitHub API URL before the request; a download button names both the asset and SHA256SUMS URLs. No network request happens at launch.
