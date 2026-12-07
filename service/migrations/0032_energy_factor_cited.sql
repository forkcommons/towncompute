-- Replace the placeholder energy factor seeded by 0009 with a published,
-- cited figure. Only the untouched placeholder row is changed, so a factor
-- an admin already set is kept.
--
-- Source: Husom et al., "The Price of Prompting: Profiling Energy Use in
-- Large Language Models Inference" (MELODI), arXiv 2407.16893, Table III:
-- llama3-8b averages 1.34e-4 kWh per response over 255.2 response tokens,
-- which is 0.525 Wh per 1,000 output tokens.
UPDATE energy_factors
SET wh_per_1k_output_tokens = 0.525,
    source_url = 'https://arxiv.org/abs/2407.16893',
    as_of = CURRENT_DATE
WHERE model_pattern = '*'
  AND source_url = 'placeholder, needs review';
