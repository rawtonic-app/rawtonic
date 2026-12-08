### Fixes
- AI Denoise accounts for each model's background GPU check separately and keeps the check's memory reserved if it runs past its time limit.
- The preview stops retrying GPU startup after the first startup attempt fails.
