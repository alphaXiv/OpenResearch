import json, types, urllib.error, urllib.request
from pathlib import Path


class HfApi:
    def __init__(self, endpoint, token):
        self.endpoint, self.token = endpoint, token

    def _request(self, method, path, body):
        request = urllib.request.Request(f"{self.endpoint}{path}", data=body, method=method, headers={"authorization": f"Bearer {self.token}", "content-type": "application/json"})
        try:
            with urllib.request.urlopen(request) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            error.response = types.SimpleNamespace(status_code=error.code)
            raise

    def sync_job_volume(self, source, mount_path, *, remote_name, read_only, namespace):
        bucket = f"{namespace}/jobs-artifacts"
        for file in Path(source).iterdir():
            self._request("PUT", f"/fake-upload/{bucket}/{remote_name}/{file.name}", file.read_bytes())
        return {"type": "bucket", "source": bucket, "path": remote_name, "mountPath": mount_path, "readOnly": read_only}

    def run_job(self, *, image, command, env, secrets, flavor, timeout, labels, volumes, namespace):
        spec = {"dockerImage": image, "command": command, "arguments": [], "environment": env, "secrets": secrets, "flavor": flavor, "timeoutSeconds": timeout, "labels": labels, "volumes": volumes}
        return types.SimpleNamespace(**self._request("POST", f"/api/jobs/{namespace}", json.dumps(spec).encode()))
