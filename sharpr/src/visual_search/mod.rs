//! Visual search: find images by describing them (`ROADMAP.md` Phase 5,
//! decisions D22–D24).
//!
//! EmbeddingGemma 2 turns images and search words into vectors in the same
//! space; a search ranks images by how close their vectors are to the
//! words'. The model runs in `llama-server` child processes that Sharpr
//! starts on demand and talks to only over loopback (`runtime`). The user
//! installs the model files once into a folder Sharpr checks (`files`);
//! nothing is downloaded. Vectors live in their own SQLite file, keyed by
//! content fingerprint (`store`), so deleting it loses nothing but time.
//! Everything here is GTK-free.

pub mod files;
pub mod index;
pub mod prepare;
pub mod runtime;
pub mod search;
pub mod similar;
pub mod store;

/// Length of every EmbeddingGemma 2 vector.
pub const DIMENSIONS: usize = 768;

/// Bumped whenever image preparation changes, so vectors made the old way
/// are no longer used.
pub const PREPARATION_VERSION: u32 = 1;

/// What EmbeddingGemma expects in front of a search query; the Phase 3
/// benchmark used the same prompt.
pub const QUERY_PROMPT: &str = "task: search result | query: ";

/// Cosine similarity of two unit vectors (8-wide unrolled for SIMD/AVX2).
pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0.0f32; 8];
    let (chunks_a, rem_a) = a.as_chunks::<8>();
    let (chunks_b, rem_b) = b.as_chunks::<8>();
    for (ca, cb) in chunks_a.iter().zip(chunks_b) {
        for i in 0..8 {
            acc[i] += ca[i] * cb[i];
        }
    }
    let mut sum = (acc[0] + acc[1]) + (acc[2] + acc[3]) + (acc[4] + acc[5]) + (acc[6] + acc[7]);
    for (&x, &y) in rem_a.iter().zip(rem_b) {
        sum += x * y;
    }
    sum
}

/// Computes `(dot(q, v), dot(s, v))` in a single memory pass over `v`.
pub(crate) fn dual_similarity(q: &[f32], s: &[f32], v: &[f32]) -> (f32, f32) {
    let n = q.len().min(s.len()).min(v.len());
    let (q, s, v) = (&q[..n], &s[..n], &v[..n]);
    let mut acc_q = [0.0f32; 8];
    let mut acc_s = [0.0f32; 8];
    let (cq, rq) = q.as_chunks::<8>();
    let (cs, rs) = s.as_chunks::<8>();
    let (cv, rv) = v.as_chunks::<8>();
    for ((a, b), c) in cq.iter().zip(cs).zip(cv) {
        for i in 0..8 {
            acc_q[i] += a[i] * c[i];
            acc_s[i] += b[i] * c[i];
        }
    }
    let mut sum_q = (acc_q[0] + acc_q[1])
        + (acc_q[2] + acc_q[3])
        + (acc_q[4] + acc_q[5])
        + (acc_q[6] + acc_q[7]);
    let mut sum_s = (acc_s[0] + acc_s[1])
        + (acc_s[2] + acc_s[3])
        + (acc_s[4] + acc_s[5])
        + (acc_s[6] + acc_s[7]);
    for ((&a, &b), &c) in rq.iter().zip(rs).zip(rv) {
        sum_q += a * c;
        sum_s += b * c;
    }
    (sum_q, sum_s)
}
