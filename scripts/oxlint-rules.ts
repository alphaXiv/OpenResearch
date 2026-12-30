import noAdHocScreenshots from './oxlint-rules/no-ad-hoc-screenshots.ts'
import noForcedActions from './oxlint-rules/no-forced-actions.ts'
import noInternalChecks from './oxlint-rules/no-internal-checks.ts'
import noMkfifo from './oxlint-rules/no-mkfifo.ts'
import noMockedResponses from './oxlint-rules/no-mocked-responses.ts'
import noNetworkidle from './oxlint-rules/no-networkidle.ts'
import noRawApiPaths from './oxlint-rules/no-raw-api-paths.ts'
import noSerialMode from './oxlint-rules/no-serial-mode.ts'
import noSleep from './oxlint-rules/no-sleep.ts'
import noToPass from './oxlint-rules/no-to-pass.ts'
import noUnconditionalSkip from './oxlint-rules/no-unconditional-skip.ts'
import requireOnScreenCheck from './oxlint-rules/require-on-screen-check.ts'
import themeTokensOnly from './oxlint-rules/theme-tokens-only.ts'

export default {
  meta: { name: 'orx' },
  rules: {
    'no-ad-hoc-screenshots': noAdHocScreenshots,
    'no-forced-actions': noForcedActions,
    'no-internal-checks': noInternalChecks,
    'no-mkfifo': noMkfifo,
    'no-mocked-responses': noMockedResponses,
    'no-networkidle': noNetworkidle,
    'no-raw-api-paths': noRawApiPaths,
    'no-serial-mode': noSerialMode,
    'no-sleep': noSleep,
    'no-to-pass': noToPass,
    'no-unconditional-skip': noUnconditionalSkip,
    'require-on-screen-check': requireOnScreenCheck,
    'theme-tokens-only': themeTokensOnly,
  },
}
