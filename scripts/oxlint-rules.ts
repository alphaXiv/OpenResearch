import noRawApiPaths from './oxlint-rules/no-raw-api-paths.ts'
import themeTokensOnly from './oxlint-rules/theme-tokens-only.ts'

export default {
  meta: { name: 'orx' },
  rules: {
    'no-raw-api-paths': noRawApiPaths,
    'theme-tokens-only': themeTokensOnly,
  },
}
