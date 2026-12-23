//! Plays copying, moving, deleting and new folders through: the questions of a job, its window, masks.
use super::*;
use crate::e2e::*;

impl Rig {
    /// Works until the job in front asks something; the number of the question.
    pub fn asks(&mut self) -> u8 {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            if let Some(j) = self.app.job.as_ref().filter(|j| j.ask.is_some()) {
                let why = j.why;
                self.settle();
                return why;
            }
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![], NONE);
        }
        panic!("the job did not ask");
    }
}
