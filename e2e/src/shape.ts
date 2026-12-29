export type Check<T> = (value: unknown) => value is T
type Test = (value: unknown) => boolean
type Shapes = Record<string, Check<unknown>>
type Optional<S extends Shapes> = { [K in keyof S]: unknown extends Checked<S[K]> ? never : undefined extends Checked<S[K]> ? K : never }[keyof S]
type Simplify<T> = { [K in keyof T]: T[K] }

export type Checked<C> = C extends Check<infer T> ? T : never
type Fields<S extends Shapes> = Simplify<{ [K in Exclude<keyof S, Optional<S>>]: Checked<S[K]> } & { [K in Optional<S>]?: Checked<S[K]> }>

const passes = (value: unknown, check: Test) => check(value)

export const string: Check<string> = (value) => typeof value === 'string'
export const number: Check<number> = (value) => typeof value === 'number'
export const boolean: Check<boolean> = (value) => typeof value === 'boolean'
export const nothing: Check<null> = (value) => value === null
export const anything: Check<unknown> = (_value): _value is unknown => true

export const literal = <const T extends string | number | boolean>(...allowed: T[]): Check<T> => (value): value is T => allowed.some((one) => one === value)
export const optional = <T>(check: Check<T>): Check<T | undefined> => (value): value is T | undefined => value === undefined || check(value)
export const nullish = <T>(check: Check<T>): Check<T | null | undefined> => (value): value is T | null | undefined => value === undefined || value === null || check(value)
export const either = <T extends Check<unknown>[]>(...checks: T): Check<Checked<T[number]>> => (value): value is Checked<T[number]> => checks.some((check) => passes(value, check))
const each = (values: unknown[], check: Test) => values.every((value) => check(value))
export const array = <T>(check: Check<T>): Check<T[]> => (value): value is T[] => Array.isArray(value) && each(value, check)
export const record = <T>(check: Check<T>): Check<Record<string, T>> => (value): value is Record<string, T> => typeof value === 'object' && value !== null && each(Object.values(value), check)
export const object = <S extends Shapes>(shape: S): Check<Fields<S>> => (value): value is Fields<S> =>
  typeof value === 'object' && value !== null && Object.entries(shape).every(([key, check]) => check(Reflect.get(value, key)))

export function checked<T>(check: Check<T>, value: unknown): T {
  if (check(value)) return value
  throw new Error(`Unexpected shape: ${JSON.stringify(value)}`)
}

export const parse = <T>(check: Check<T>, text: string) => checked(check, JSON.parse(text))

export function present<T>(value: T, what = 'a value'): NonNullable<T> {
  if (value === null || value === undefined) throw new Error(`Expected ${what}, got ${String(value)}`)
  return value
}
