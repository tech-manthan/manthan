// Code blocks (Expressive Code): one dark "plate" in both colour modes, as in the design and the
// console. The colours are those of the Instrument theme (web/admin/src/index.css).
const plate = {
  name: 'manthan-plate',
  type: 'dark',
  colors: {
    'editor.background': '#1B1C1E',
    'editor.foreground': '#F1F1EF',
    'editor.selectionBackground': '#3A3C40',
    'terminal.background': '#1B1C1E',
    'terminal.foreground': '#F1F1EF',
  },
  tokenColors: [
    { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: '#8E9095' } },
    { scope: ['string', 'string.quoted', 'string.template'], settings: { foreground: '#D7D2C6' } },
    {
      scope: ['keyword', 'storage', 'constant', 'constant.numeric', 'constant.language', 'support.function.builtin', 'entity.name.tag', 'variable.other.env'],
      settings: { foreground: '#FF9A6B' },
    },
    { scope: ['variable', 'entity.name.function', 'support.function'], settings: { foreground: '#F1F1EF' } },
    { scope: ['punctuation', 'meta.brace'], settings: { foreground: '#C9CACC' } },
  ],
};

/** @type {import('@astrojs/starlight/expressive-code').StarlightExpressiveCodeOptions} */
export default {
  themes: [plate],
  useStarlightDarkModeSwitch: false,
  useStarlightUiThemeColors: false,
  styleOverrides: {
    borderRadius: '8px',
    borderColor: '#3A3C40',
    codeFontFamily: "'IBM Plex Mono', ui-monospace, SFMono-Regular, Menlo, monospace",
    uiFontFamily: "'IBM Plex Sans', ui-sans-serif, system-ui, sans-serif",
    codeFontSize: '0.84375rem',
    codeLineHeight: '1.65',
    codePaddingBlock: '1rem',
    codePaddingInline: '1.125rem',
    frames: {
      editorBackground: '#1B1C1E',
      terminalBackground: '#1B1C1E',
      editorTabBarBackground: '#1B1C1E',
      editorActiveTabBackground: '#1B1C1E',
      editorActiveTabIndicatorTopColor: 'transparent',
      editorActiveTabIndicatorBottomColor: '#F1F1EF',
      editorTabBarBorderBottomColor: '#3A3C40',
      terminalTitlebarBackground: '#1B1C1E',
      terminalTitlebarBorderBottomColor: '#3A3C40',
      terminalTitlebarForeground: '#A3A5A9',
      terminalTitlebarDotsForeground: '#3A3C40',
      inlineButtonForeground: '#F1F1EF',
      inlineButtonBorder: '#3A3C40',
      frameBoxShadowCssValue: 'none',
      tooltipSuccessBackground: '#17734A',
    },
  },
};
