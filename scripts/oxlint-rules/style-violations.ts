const arbitraryText = /\btext-\[([^\]\s"'`]+)\]/g
const arbitraryColor = /\b(?:accent|bg|border(?:-[trblxyse])?|caret|decoration|divide(?:-[xy])?|fill|outline|ring(?:-offset)?|stroke)-\[([^\]\s"'`]+)\]/g
const colorOnlyArbitrary = /\b(?<!mask-[a-z]+-)(?:from|placeholder|shadow|to|via)-\[[^\]\s"'`]+\]/g
const rawColor = /#[\da-fA-F]{3,8}(?![\da-fA-F])|(?:color-mix|color|hsla?|lab|lch|light-dark|oklab|oklch|rgba?)\(/g
const colorValue = /^(?:#|[a-z]+$|var\(--|(?:color-mix|color|hsla?|lab|lch|light-dark|oklab|oklch|rgba?)\()/i
const svgPaintAttribute = /\b(?:fill|floodColor|lightingColor|stopColor|stroke)\s*=\s*["'][^"']*$/

const useToken = 'Use a token from ui/src/css/theme.css.'

function isSvgPaintValue(source: string, index: number) {
  return svgPaintAttribute.test(source.slice(Math.max(0, index - 120), index))
}

export function findStyleViolations(source: string, { allowRawColors = false } = {}) {
  const violations: { index: number; text: string; message: string }[] = []
  const report = (index: number, text: string, kind: string) => {
    violations.push({ index, text, message: `${kind}: ${text}. ${useToken}` })
  }

  for (const { 0: text, 1: value, index } of source.matchAll(arbitraryText)) {
    report(index, text, colorValue.test(value) ? 'Arbitrary color' : 'Arbitrary text size')
  }
  for (const { 0: text, index } of source.matchAll(colorOnlyArbitrary)) {
    report(index, text, 'Arbitrary color')
  }
  for (const { 0: text, 1: value, index } of source.matchAll(arbitraryColor)) {
    if (colorValue.test(value)) report(index, text, 'Arbitrary color')
  }
  if (allowRawColors) return violations

  const classes = [...violations]
  for (const { 0: text, index } of source.matchAll(rawColor)) {
    const insideClass = classes.some((found) => index >= found.index && index < found.index + found.text.length)
    if (!insideClass && !isSvgPaintValue(source, index)) report(index, text, 'Raw color')
  }
  return violations
}
