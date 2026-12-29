use crate::{consensus::ConsensusGraphStatistics, sync::SyncGraphStatistics};
use metrics::{Gauge, GaugeUsize};
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
lazy_static! {
    static ref SYNC_INSERTED_HEADER_COUNT: Arc<dyn Gauge<usize>> =
        GaugeUsize::register_with_group(
            "graph_statistic",
            "sync_graph_inserted_header_count"
        );
    static ref SYNC_INSERTED_BLOCK_COUNT: Arc<dyn Gauge<usize>> =
        GaugeUsize::register_with_group(
            "graph_statistic",
            "sync_graph_inserted_block_count"
        );
    static ref CONSENSUS_INSERTED_BLOCK_COUNT: Arc<dyn Gauge<usize>> =
        GaugeUsize::register_with_group(
            "graph_statistic",
            "consensus_graph_inserted_header_count"
        );
}

pub type SharedStatistics = Arc<Statistics>;

#[derive(Debug)]
pub struct StatisticsInner {
    pub sync_graph: SyncGraphStatistics,
    pub consensus_graph: ConsensusGraphStatistics,
}

impl StatisticsInner {
    pub fn new() -> Self {
        StatisticsInner {
            sync_graph: SyncGraphStatistics::new(),
            consensus_graph: ConsensusGraphStatistics::new(),
        }
    }
}

pub struct Statistics {
    pub inner: RwLock<StatisticsInner>,
    last_logged: Mutex<Option<(usize, usize, usize)>>,
}

impl Statistics {
    pub fn new() -> Self {
        Statistics {
            inner: RwLock::new(StatisticsInner::new()),
            last_logged: Mutex::new(None),
        }
    }

    pub fn inc_sync_graph_inserted_block_count(&self) {
        let mut inner = self.inner.write();
        inner.sync_graph.inserted_block_count += 1;
        SYNC_INSERTED_BLOCK_COUNT.update(inner.sync_graph.inserted_block_count)
    }

    pub fn inc_sync_graph_inserted_header_count(&self) {
        let mut inner = self.inner.write();
        inner.sync_graph.inserted_header_count += 1;
        SYNC_INSERTED_HEADER_COUNT
            .update(inner.sync_graph.inserted_header_count)
    }

    pub fn inc_consensus_graph_processed_block_count(&self) {
        self.inner.write().consensus_graph.processed_block_count += 1;
    }

    pub fn inc_consensus_graph_activated_block_count(&self) {
        self.inner.write().consensus_graph.activated_block_count += 1;
    }

    pub fn set_consensus_graph_inserted_block_count(&self, count: usize) {
        let mut inner = self.inner.write();
        inner.consensus_graph.inserted_block_count = count;
        CONSENSUS_INSERTED_BLOCK_COUNT
            .update(inner.consensus_graph.inserted_block_count)
    }

    pub fn get_consensus_graph_processed_block_count(&self) -> usize {
        self.inner.read().consensus_graph.processed_block_count
    }

    pub fn clear_sync_and_consensus_graph_statistics(&self) {
        let mut inner = self.inner.write();
        inner.sync_graph.clear();
        inner.consensus_graph.clear();
        *self.last_logged.lock() = None;
    }

    fn compute_deltas(
        &self, headers: usize, blocks: usize, processed: usize,
    ) -> (usize, usize, usize) {
        let mut last = self.last_logged.lock();
        let deltas = match *last {
            Some((prev_headers, prev_blocks, prev_processed)) => (
                headers.saturating_sub(prev_headers),
                blocks.saturating_sub(prev_blocks),
                processed.saturating_sub(prev_processed),
            ),
            None => (0, 0, 0),
        };
        *last = Some((headers, blocks, processed));
        deltas
    }

    pub fn log_statistics(&self) {
        let (headers, blocks, inserted, activated, processed) = {
            let inner = self.inner.read();
            (
                inner.sync_graph.inserted_header_count,
                inner.sync_graph.inserted_block_count,
                inner.consensus_graph.inserted_block_count,
                inner.consensus_graph.activated_block_count,
                inner.consensus_graph.processed_block_count,
            )
        };
        let (d_headers, d_blocks, d_processed) =
            self.compute_deltas(headers, blocks, processed);
        info!(
            "Statistics: sync_graph(headers: {} (+{}), blocks: {} (+{})), \
             consensus_graph(inserted: {}, activated: {}, processed: {} (+{}))",
            headers, d_headers, blocks, d_blocks, inserted, activated, processed, d_processed,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics_delta_tracking_and_reset() {
        let stats = Statistics::new();
        // Initial baseline yields zero deltas.
        assert_eq!(stats.compute_deltas(1, 1, 0), (0, 0, 0));

        // Subsequent snapshots return increments since the previous sample.
        assert_eq!(stats.compute_deltas(101, 21, 15), (100, 20, 15));
        assert_eq!(stats.compute_deltas(101, 21, 15), (0, 0, 0));

        // Clearing statistics resets the delta baseline.
        stats.clear_sync_and_consensus_graph_statistics();
        assert_eq!(stats.compute_deltas(1, 1, 0), (0, 0, 0));
    }
}
