import { execFileSync, spawn } from 'node:child_process'
import { once } from 'node:events'
import { appendFileSync, existsSync, mkdirSync, openSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { type Checked, number, object, optional, parse, present, string } from './shape.ts'

const jobCheck = object({ id: string, name: string, state: string, output: string, script: string, pid: optional(number) })
type Job = Checked<typeof jobCheck>

const [program, ...args] = process.argv.slice(2)
const root = path.join(present(process.env.HOME, 'HOME'), 'slurm')
mkdirSync(root, { recursive: true })
const held = path.join(root, 'held')
const file = (id: string) => path.join(root, `${id}.json`)
const read = (id: string) => parse(jobCheck, readFileSync(file(id), 'utf8'))
const jobs = () => readdirSync(root).filter((name) => name.endsWith('.json')).map((name) => read(path.basename(name, '.json')))
const active = ({ state }: Job) => state === 'PENDING' || state === 'RUNNING'

function save(job: Job) {
  const part = `${file(job.id)}.${process.pid}`
  writeFileSync(part, JSON.stringify(job))
  renameSync(part, file(job.id))
}

function option(long: string, short?: string) {
  const inline = args.find((arg) => arg.startsWith(`--${long}=`))
  if (inline) return inline.slice(long.length + 3)
  return short && args.includes(short) ? args[args.indexOf(short) + 1] : undefined
}

function schedule() {
  if (existsSync(held)) return
  for (const { id } of jobs().filter(({ state }) => state === 'PENDING')) spawn(process.execPath, [import.meta.filename, 'slurmd', id], { detached: true, stdio: 'ignore' }).unref()
}

function claim(id: string) {
  try {
    writeFileSync(path.join(root, `${id}.started`), '', { flag: 'wx' })
    return true
  } catch (error) {
    if (error instanceof Error && 'code' in error && error.code === 'EEXIST') return false
    throw error
  }
}

async function runJob(id: string) {
  const job = read(id)
  if (job.state !== 'PENDING' || !claim(id)) return
  const output = openSync(job.output, 'w')
  const child = spawn('bash', ['-c', job.script], { env: { ...process.env, SLURM_JOB_ID: id }, detached: true, stdio: ['ignore', output, output] })
  save({ ...job, state: 'RUNNING', pid: child.pid })
  await once(child, 'exit')
  const ended = read(id)
  if (ended.state === 'RUNNING') save({ ...ended, state: child.exitCode === 0 ? 'COMPLETED' : 'FAILED' })
}

function processesOf({ pid }: Job) {
  const rows = execFileSync('ps', ['-A', '-o', 'pid=,ppid=,stat='], { encoding: 'utf8' }).trim().split('\n').map((row) => row.trim().split(/\s+/)).filter(([, , stat]) => !stat.startsWith('Z'))
  const found = rows.filter(([id]) => Number(id) === pid).map(([id]) => id)
  for (const parent of found) found.push(...rows.filter(([, ppid]) => ppid === parent).map(([id]) => id))
  return found.map(Number)
}

function end(job: Job, state: string) {
  save({ ...job, state })
  if (!job.pid) return
  appendFileSync(job.output, `slurmstepd: error: *** JOB ${job.id} ON slurmnode CANCELLED AT ${new Date().toISOString().slice(0, 19)} ***\n`)
  const processes = processesOf(job)
  for (const signal of ['SIGCONT', 'SIGTERM', 'SIGKILL']) {
    for (const pid of processes) {
      try {
        process.kill(pid, signal)
      } catch (error) {
        if (!(error instanceof Error && 'code' in error && error.code === 'ESRCH')) throw error
      }
    }
  }
}

function squeue() {
  const ids = option('jobs', '-j')?.split(',')
  const names = option('name')?.split(',')
  const known = jobs()
  if (ids?.length === 1 && !known.some(({ id }) => id === ids[0])) {
    process.stderr.write('slurm_load_jobs error: Invalid job id specified\n')
    process.exitCode = 1
    return
  }
  const shown = known.filter((job) => (!ids || ids.includes(job.id)) && (!names || names.includes(job.name)) && (option('states') === 'all' || active(job)))
  for (const { id, name, state } of shown) {
    const reason = { PENDING: 'Priority', NODE_FAIL: 'NodeDown', FAILED: 'NonZeroExitCode' }[state] ?? 'None'
    const fields: Record<string, string> = { i: id, j: name, T: state, r: reason, N: state === 'PENDING' ? '' : 'slurmnode', b: 'N/A' }
    console.info(present(option('format', '-o'), '--format').replace(/%(\w)/g, (_, field: string) => fields[field]))
  }
}

if (program === 'sbatch') {
  const job = { id: String(jobs().length + 4000), name: present(option('job-name'), '--job-name'), state: 'PENDING', output: present(option('output'), '--output'), script: readFileSync(0, 'utf8') }
  if (!args.includes('--no-requeue')) throw new Error('orx never lets Slurm requeue a run')
  save(job)
  console.info(job.id)
} else if (program === 'scancel') {
  for (const job of jobs().filter((job) => job.name === option('name') && active(job))) end(job, 'CANCELLED')
} else if (program === 'squeue') {
  squeue()
  schedule()
} else if (program === 'sacct') {
  process.stderr.write('Slurm accounting storage is disabled\n')
  process.exitCode = 1
} else if (program === 'slurmd') {
  await runJob(args[0])
} else if (program === 'hold') {
  writeFileSync(held, '')
} else if (program === 'release') {
  rmSync(held)
  schedule()
} else if (program === 'fail') {
  end(present(jobs().find(({ name }) => name === args[0]), args[0]), 'NODE_FAIL')
} else if (program === 'state') {
  process.stdout.write(present(jobs().find(({ name }) => name === args[0]), args[0]).state)
} else {
  throw new Error(`fake slurm: ${program} is not faked`)
}
