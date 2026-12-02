# Assistant test set

How well a model drives Smriti's Assistant: given what someone types, does it
call the right tools with the right people, places, dates and things, and
end the right way (show photos, propose an album, propose a cleanup, ask)?

| File | What it is |
|---|---|
| `cases.jsonl` | The test set: requests and what each should end with. Built by `make_cases.py`. |
| `tools.json` | The app's system prompt and tools, kept in sync by the test `eval_set_uses_the_app_tools` (`SMRITI_UPDATE_EVAL=1` rewrites it). |
| `run_eval.py` | Plays every request through the app's tool loop against a made-up library and scores it. |
| `make_training_data.py` | Fine-tuning data: a teacher model plays the same kind of requests (other names and places), and only conversations that pass are kept. |

Run against anything that speaks the OpenAI chat API, for example a local
model:

```sh
llama-server -m model.gguf --jinja --reasoning-budget 0 --port 8080
python eval/assistant/run_eval.py --base-url http://127.0.0.1:8080/v1 --limit 40
```

A run that is still calling tools after the app's 8 steps fails, as it
would in the app.
