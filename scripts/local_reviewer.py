"""Exercise the local review command without sending credentials to MCP."""
import json
import subprocess


class LocalReviewer:
    def __init__(self, binary, project):
        self.binary = binary
        self.project = project

    def tool(self, name, arguments):
        result = subprocess.run(
            [self.binary, "project", "review", self.project, name],
            input=json.dumps(arguments) + "\n", text=True, capture_output=True,
        )
        return result.returncode != 0, json.loads(result.stderr if result.returncode else result.stdout)
