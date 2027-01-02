import path from 'node:path'
import { installScript } from '../src/fake-command.ts'
import { expect, test } from '../src/test.ts'

test('Kaggle accounts keep distinct permissions, quotas and destinations', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  installScript(path.join(orx.root, 'bin', 'secret-tool'), `
case "$1" in
  store) cat > "$HOME/$7" ;;
  lookup) [ -f "$HOME/$5" ] && cat "$HOME/$5" ;;
  clear) rm -f "$HOME/$5" ;;
esac`)
  installScript(path.join(orx.config, 'envs/gputty/bin/python'), `
exec python3 -c '
import json, sys, time
request = json.load(sys.stdin)
name = {"demo-alice":"alice", "demo-bob":"bob", "":None}[request["token"]]
if request["action"] == "verify":
    print(json.dumps(dict(username=name)))
elif request["action"] == "start":
    assert request["kind"] == "gpu" and request["username"] == name == "bob"
    print(json.dumps(dict(id="123",url="https://sim.invalid",public=dict(
        kind="gpu", sessionId="123", runId=None, status="starting", started=int(time.time()*1000)))))
elif request["action"] == "poll":
    session = request["session"]
    session["public"]["status"] = "ready"
    print(json.dumps(session))
elif request["action"] == "usage":
    assert name is None and request["session"]["id"] == "123"
    print(json.dumps(dict(cpu="Intel Xeon",sample="""@@nproc
4
@@gpus
0, GPU-0, Tesla T4, 68, 6832, 15360, 56, 54.7, 70.0
1, GPU-1, Tesla T4, 74, 7540, 15360, 61, 59.2, 70.0
@@gpus.exit
0
""")))
elif request["action"] == "stop":
    assert name == "bob" and request["session"]["id"] == "123"
    print("{}")
else:
    assert request["action"] == "quota" and request["username"] == name
    used = 7 if name == "bob" else 3.5
    print(json.dumps(dict(checkedAt=int(time.time()*1000), resources=[
        dict(kind="gpu", used=used, total=30, remaining=30-used),
        dict(kind="tpu", used=0, total=20, remaining=20)])))
'`)
  const project = await orx.createProject('Kaggle hardware check')
  await page.goto(`${orx.url}/projects/${project.id}/settings/compute`)
  await page.getByRole('button', { name: 'Add compute' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: /Kaggle/ }).click()
  const token = dialog.getByLabel('API token', { exact: true })
  const connect = dialog.getByRole('button', { name: 'Connect', exact: true })
  await token.fill('demo-alice')
  const cpu = dialog.getByRole('checkbox', { name: 'CPU' })
  await cpu.uncheck()
  await expect(connect).toBeDisabled()
  await cpu.check()
  await connect.click()
  await dialog.getByRole('button', { name: /Add account/ }).click()
  await expect(token).toHaveValue('')
  await token.fill('demo-bob')
  await cpu.uncheck()
  await dialog.getByRole('checkbox', { name: 'GPU' }).check()
  await dialog.getByRole('checkbox', { name: 'TPU' }).check()
  await connect.click()
  const alice = dialog.getByRole('group', { name: 'alice' })
  const bob = dialog.getByRole('group', { name: 'bob' })
  await expect(bob.getByRole('button', { name: 'Start GPU' })).toBeEnabled()
  await expect(bob.getByRole('button', { name: 'Start TPU' })).toBeEnabled()
  await expect(bob.getByRole('button', { name: 'Start CPU' })).toHaveCount(0)
  await expect(alice.getByRole('button', { name: 'Start CPU' })).toBeEnabled()
  await expect(alice.getByRole('button', { name: 'Start GPU' })).toHaveCount(0)
  await expect(alice.getByRole('progressbar', { name: 'GPU' })).toHaveAttribute('value', '3.5')
  await expect(bob.getByRole('progressbar', { name: 'GPU' })).toHaveAttribute('value', '7')
  await dialog.getByRole('button', { name: 'Done' }).click()
  const form = page.getByRole('form', { name: 'Kaggle hardware check' })
  await form.getByRole('button', { name: /Default/ }).click()
  await form.getByRole('button', { name: /Kaggle/ }).click()
  await form.getByRole('button', { name: 'Choose account and hardware' }).click()
  await expect(form.getByRole('button', { name: 'alice:gpu' })).toHaveCount(0)
  await form.getByRole('button', { name: 'bob:tpu' }).click()
  await expect(page.getByRole('button', { name: 'Reset to default' })).toBeVisible()
  await page.reload()
  await expect(form.getByRole('button', { name: 'bob:tpu' })).toBeVisible()
  await page.getByRole('button', { name: 'Reset to default' }).click()
  await expect(form.getByRole('button', { name: /Default/ })).toBeVisible()
  await page.getByRole('button', { name: 'Kaggle (gputty)', exact: true }).click()
  await bob.getByRole('button', { name: 'Start GPU' }).click()
  await page.getByRole('dialog', { name: 'Start GPU' }).getByRole('button', { name: 'Start GPU' }).click()
  await expect(bob.getByRole('button', { name: 'Stop' })).toBeVisible()
  await dialog.getByRole('button', { name: 'Done' }).click()
  await page.getByRole('button', { name: 'Machines', exact: true }).click()
  const machine = page.getByRole('dialog', { name: 'Machines' }).getByRole('button', { name: /Kaggle · @bob · GPU/ })
  await expect(machine).toContainText('Tesla T4', { timeout: 20000 })
  await machine.click()
  await expect(dialog).toContainText('68%')
  await expect(dialog).toContainText('74%')
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: 'Kaggle (gputty)', exact: true }).click()
  await bob.getByRole('button', { name: 'Stop' }).click()
  await page.getByRole('dialog', { name: 'Stop' }).getByRole('button', { name: 'Stop' }).click()
  await expect(bob.getByRole('button', { name: 'Start GPU' })).toBeVisible()
  for (const group of [bob, alice]) {
    await group.getByRole('button', { name: 'Disconnect' }).click()
    await page.getByRole('dialog', { name: 'Disconnect' }).getByRole('button', { name: 'Disconnect' }).click()
    await expect(group).toHaveCount(0)
  }
  await expect(token).toHaveValue('')
})
