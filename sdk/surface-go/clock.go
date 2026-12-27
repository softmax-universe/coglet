package surface

import (
	"errors"
	"time"
)

// elapsedClock counts monotonic microseconds from base.
func elapsedClock(base uint64) func() uint64 {
	start := time.Now()
	return func() uint64 { return base + uint64(time.Since(start).Microseconds()) }
}

func (s *Surface) now() (uint64, error) {
	n := s.clock()
	if n < s.lastClock {
		return 0, errors.New("clock rollback")
	}
	s.lastClock = n
	s.ledger.data.Clock = n
	return n, nil
}
