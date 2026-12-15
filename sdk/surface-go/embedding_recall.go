package surface

import (
	"fmt"
	"math/big"
	"sort"
)

// Recorded-vector bounds are local SDK limits, not wire limits or permissions.
const (
	MaxRecallVectors          = 4096
	MaxRecallVectorDimensions = 64
)

// RecordedRecallVector binds an exact key to an already-recorded int16 vector.
// Keys use the RecallRecord ID grammar. A slice preserves duplicate keys for
// validation; entries need not correspond to a record in this selection.
type RecordedRecallVector struct {
	Key    string
	Vector []int16
}

// EmbeddingRecallQuery adds explicit recorded-vector inputs to RecallQuery.
// QueryKey must name a supplied vector. BaselinePPM must be 0..999999; pass
// 300000 for the Rust store's default. Zero is a real baseline, not a default.
type EmbeddingRecallQuery struct {
	RecallQuery
	QueryKey    string
	BaselinePPM uint32
}

// SelectEmbeddingRecall is a separate opt-in offline selector over authorized
// records and caller-supplied recordings. It calls no adapter/provider, reads no
// clock or storage, and neither updates state nor injects prompt context. Callers
// own authorization, provenance, event order and any use of the returned hits.
//
// Relevance is (shared words*1000 + shared tags*2000 + similarity)*weight/1000.
// Similarity is max(cosinePPM-baseline,0)*3000/(1000000-baseline), using Rust's
// exact integer cosine (including its scaled integer-square-root rounding).
// Missing record vectors, zero norms and unequal dimensions contribute zero.
// QueryKey absence refuses; it never silently falls back to lexical-only recall.
// Positive scores qualify even without word/tag overlap. Decay, seeded draw,
// ordering and record/query limits are the same as SelectRecall.
//
// All records, keys and vectors (even unused entries) are validated before any
// output, including Limit=0. Duplicate keys/record IDs refuse. Vector dimensions
// must be 1..64 and the table has at most 4096 entries. Refusals return nil hits.
// Results own their values; inputs are not mutated or retained. Callers must not
// concurrently mutate input slices during selection.
func SelectEmbeddingRecall(records []RecallRecord, q EmbeddingRecallQuery, vectors []RecordedRecallVector, nowMS uint64) ([]RecallHit, error) {
	if q.Limit < 0 || q.Limit > MaxRecallHits || uint64(q.BaselinePPM) >= RecallPPM || !validRecallID(q.QueryKey) || len(vectors) > MaxRecallVectors {
		return nil, fmt.Errorf("embedding recall: invalid query or vector table bound")
	}
	// Reuse the existing selector's complete validation, including tag-term
	// limits and every timestamp, without running its lexical-only ranking.
	validation := q.RecallQuery
	validation.Limit = 0
	if _, err := SelectRecall(records, validation, nowMS); err != nil {
		return nil, err
	}
	table := make(map[string][]int16, len(vectors))
	for _, v := range vectors {
		if !validRecallID(v.Key) || len(v.Vector) == 0 || len(v.Vector) > MaxRecallVectorDimensions {
			return nil, fmt.Errorf("embedding recall: invalid vector key or dimension")
		}
		if _, exists := table[v.Key]; exists {
			return nil, fmt.Errorf("embedding recall: duplicate vector key")
		}
		table[v.Key] = v.Vector
	}
	queryVector, exists := table[q.QueryKey]
	if !exists {
		return nil, fmt.Errorf("embedding recall: missing query vector")
	}
	out := make([]RecallHit, 0, q.Limit)
	if q.Limit == 0 {
		return out, nil
	}
	words := recallTerms(q.Text)
	tags, _ := recallTagTerms(q.Tags) // Already validated by SelectRecall.
	for _, r := range records {
		recordTags, _ := recallTagTerms(r.Tags)
		var similar uint64
		cosine := recallCosinePPM(queryVector, table[r.ID])
		if cosine > int64(q.BaselinePPM) {
			similar = uint64(cosine-int64(q.BaselinePPM)) * 3000 / (RecallPPM - uint64(q.BaselinePPM))
		}
		score := (recallOverlap(recallTerms(r.Text), words)*1000 + recallOverlap(recordTags, tags)*2000 + similar) * uint64(r.WeightPermille) / 1000
		if score == 0 {
			continue
		}
		chance := RecallPPM
		if !r.Pinned {
			chance = RecallChancePPM(recallElapsed(nowMS-r.LastUsedMS, q.ForgetfulnessPermille), r.StabilityMS)
		}
		if recallDraw(q.Seed, r.ID) >= chance {
			continue
		}
		out = append(out, RecallHit{ID: r.ID, Text: r.Text, Score: score, ChancePPM: chance})
		sort.Slice(out, func(i, j int) bool {
			if out[i].Score != out[j].Score {
				return out[i].Score > out[j].Score
			}
			return out[i].ID < out[j].ID
		})
		if len(out) > q.Limit {
			out = out[:q.Limit]
		}
	}
	return out, nil
}

// For validated <=64-dimensional int16 vectors, dot/norm sums fit int64.
// The scaled norm product needs up to 112 bits; use big.Int before multiplying.
// Quo truncates signed division toward zero, exactly as Rust i128 division does.
func recallCosinePPM(a, b []int16) int64 {
	if len(a) == 0 || len(a) != len(b) {
		return 0
	}
	var dot, aa, bb int64
	for i, x := range a {
		x, y := int64(x), int64(b[i])
		dot += x * y
		aa += x * x
		bb += y * y
	}
	var denom, numerator big.Int
	denom.Mul(big.NewInt(aa), big.NewInt(bb))
	denom.Mul(&denom, big.NewInt(int64(RecallPPM*RecallPPM)))
	denom.Sqrt(&denom)
	if denom.Sign() == 0 {
		return 0
	}
	numerator.Mul(big.NewInt(dot), big.NewInt(int64(RecallPPM*RecallPPM)))
	return numerator.Quo(&numerator, &denom).Int64()
}
