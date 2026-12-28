import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, openSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'

type Job = { id: string; name: string; state: string; output: string; script: string }

const [program, ...args] = process.argv.slice(2)
const root = path.join(process.env.HOME!, 'slurm')
mkdirSync(root, { recursive: true })
const file = (id: string) => path.join(root, `${id}.json`)
const jobs = () => readdirSync(root).filter((name) => name.endsWith('.json')).map((name): Job => JSON.parse(readFileSync(path.join(root, name), 'utf8')))
const save = (job: Job) => writeFileSync(file(job.id), JSON.stringify(job))
const option = (name: string) => args.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3)

function start(job: Job) {
  save({ ...job, state: 'RUNNING' })
  const output = openSync(job.output, 'a')
  const script = `bash -c "$1"; exec "$2" "$3" ended "$4"`
  spawn('bash', ['-c', script, 'slurmd', job.script, process.execPath, import.meta.filename, job.id], { env: { ...process.env, SLURM_JOB_ID: job.id }, detached: true, stdio: ['ignore', output, output] }).unref()
}

if (program === 'sbatch') {
  const job = { id: String(jobs().length + 4000), name: option('job-name')!, state: 'PENDING', output: option('output')!, script: readFileSync(0, 'utf8') }
  if (!args.includes('--no-requeue')) throw new Error('orx never lets Slurm requeue a run')
  const next = path.join(root, 'next')
  if (existsSync(next)) save({ ...job, state: readFileSync(next, 'utf8') })
  else start(job)
  console.log(job.id)
} else if (program === 'next') {
  writeFileSync(path.join(root, 'next'), args[0])
} else if (program === 'state') {
  process.stdout.write(jobs().find(({ name }) => name === args[0])!.state)
} else if (program === 'start') {
  rmSync(path.join(root, 'next'))
  for (const job of jobs().filter(({ state }) => state === 'PENDING')) start(job)
} else if (program === 'ended') {
  const job: Job = JSON.parse(readFileSync(file(args[0]), 'utf8'))
  if (job.state === 'RUNNING') save({ ...job, state: 'COMPLETED' })
} else if (program === 'scancel') {
  for (const job of jobs().filter(({ name }) => name === option('name'))) save({ ...job, state: 'CANCELLED' })
} else if (program === 'squeue' && !args.includes('-h')) {
  for (const { id, name, state } of jobs()) console.log(`${id}|${name}|${state}|None`)
} else if (program === 'squeue' && args.at(-1) === '%T') {
  const job = jobs().find(({ id }) => id === args[args.indexOf('-j') + 1])
  if (job && ['PENDING', 'RUNNING'].includes(job.state)) console.log(job.state)
}
