// The HTML page of the chat webview.

/** The page of the webview: one script and one stylesheet from the extension, nothing inline. */
export function chatHtml(options: { cspSource: string; nonce: string; script: string; style: string }): string {
  const csp = [
    "default-src 'none'",
    `style-src ${options.cspSource}`,
    `font-src ${options.cspSource}`,
    `img-src ${options.cspSource} data:`,
    `script-src 'nonce-${options.nonce}'`,
  ].join('; ');
  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<link rel="stylesheet" href="${options.style}">
<title>Manthan</title>
</head>
<body>
<div id="app"></div>
<script nonce="${options.nonce}" src="${options.script}"></script>
</body>
</html>`;
}
