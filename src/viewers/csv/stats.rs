use std::collections::{HashMap, HashSet};

use super::parser::{is_null_like, parse_numeric};

#[derive(Debug, Clone)]
pub struct NumericStats {
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    pub mean: f64,
    pub median: f64,
    pub std_dev: f64,
    pub bins: Vec<(f64, f64, usize)>,
    pub sparkline: String,
}

#[derive(Debug, Clone)]
pub struct ColumnStats {
    pub col_name: String,
    pub total_rows: usize,
    pub non_empty: usize,
    pub nulls: usize,
    pub unique: usize,
    pub numeric: Option<NumericStats>,
    pub top_values: Vec<(String, usize)>,
}

const SPARK_CHARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub fn compute_column_stats<'a, I>(col_name: &str, values: I) -> ColumnStats
where
    I: Iterator<Item = &'a str>,
{
    let mut total_rows = 0usize;
    let mut non_empty = 0usize;
    let mut nulls = 0usize;
    let mut unique_set: HashSet<&'a str> = HashSet::new();
    let mut freq: HashMap<&'a str, usize> = HashMap::new();
    let mut nums: Vec<f64> = Vec::new();

    for raw in values {
        total_rows += 1;
        let v = raw.trim();
        if is_null_like(v) {
            nulls += 1;
            continue;
        }
        non_empty += 1;
        unique_set.insert(v);
        *freq.entry(v).or_insert(0) += 1;
        if let Some(n) = parse_numeric(v) {
            nums.push(n);
        }
    }

    let mut top_vec: Vec<(String, usize)> =
        freq.into_iter().map(|(k, c)| (k.to_string(), c)).collect();
    top_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_vec.truncate(5);

    // Treat column as numeric if >= 60% of non-empty values parse as numbers
    let numeric = if !nums.is_empty() && nums.len() * 10 >= non_empty.max(1) * 6 {
        Some(compute_numeric_stats(nums))
    } else {
        None
    };

    ColumnStats {
        col_name: col_name.to_string(),
        total_rows,
        non_empty,
        nulls,
        unique: unique_set.len(),
        numeric,
        top_values: top_vec,
    }
}

fn compute_numeric_stats(mut nums: Vec<f64>) -> NumericStats {
    nums.sort_by(|a, b| a.total_cmp(b));
    let count = nums.len();
    let min = nums[0];
    let max = nums[count - 1];
    let sum: f64 = nums.iter().sum();
    let mean = sum / count as f64;
    let median = if count % 2 == 1 {
        nums[count / 2]
    } else {
        (nums[count / 2 - 1] + nums[count / 2]) / 2.0
    };
    let variance = nums.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / count as f64;
    let std_dev = variance.sqrt();

    let bin_count = 8usize;
    let mut bins = Vec::with_capacity(bin_count);
    let span = max - min;
    if !span.is_finite() || span.abs() < 1e-12 {
        bins.push((min, max, count));
    } else {
        let step = span / bin_count as f64;
        let mut counts = vec![0usize; bin_count];
        for &v in &nums {
            let ratio = ((v - min) / step).floor();
            let idx = if !ratio.is_finite() || ratio <= 0.0 {
                0
            } else {
                (ratio as usize).min(bin_count - 1)
            };
            counts[idx] += 1;
        }
        for (i, &c) in counts.iter().enumerate() {
            let lo = min + i as f64 * step;
            let hi = if i + 1 == bin_count {
                max
            } else {
                min + (i + 1) as f64 * step
            };
            bins.push((lo, hi, c));
        }
    }

    let max_bin = bins.iter().map(|b| b.2).max().unwrap_or(1).max(1);
    let sparkline: String = bins
        .iter()
        .map(|b| {
            if b.2 == 0 {
                ' '
            } else {
                let idx =
                    ((b.2 * (SPARK_CHARS.len() - 1)) as f64 / max_bin as f64).round() as usize;
                SPARK_CHARS[idx.min(SPARK_CHARS.len() - 1)]
            }
        })
        .collect();

    NumericStats {
        count,
        min,
        max,
        sum,
        mean,
        median,
        std_dev,
        bins,
        sparkline,
    }
}

pub fn format_number(v: f64) -> String {
    if v.abs() >= 1_000_000.0 || (v.abs() > 0.0 && v.abs() < 0.001) {
        format!("{v:.3e}")
    } else if (v - v.round()).abs() < 1e-6 {
        format!("{:.0}", v)
    } else {
        format!("{v:.2}")
    }
}
