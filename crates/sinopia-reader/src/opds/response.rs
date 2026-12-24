//! Cooperative response copying after the host has validated the headers.
//! The host supplies a framed body reader, a scratch buffer and a staging
//! sink. Discard staged bytes on any failure or cancellation. Only a clean
//! EOF allows the caller to proceed to parsing or publication checks.

#[derive(Debug, PartialEq, Eq)]
pub enum BodyError {
    TooLarge,
    LengthMismatch,
    EmptyBuffer,
    InvalidRead,
}

/// One response. Consuming a step prevents resuming after an I/O failure.
pub struct Body {
    remaining: usize,
    exact: bool,
}

#[must_use]
pub enum Step {
    More(Body),
    Complete,
}

impl Body {
    /// Reject a declared length outside the caller's budget before doing I/O.
    pub fn new(limit: usize, declared: Option<u64>) -> Result<Self, BodyError> {
        let remaining = match declared {
            Some(length) => usize::try_from(length)
                .ok()
                .filter(|&length| length <= limit)
                .ok_or(BodyError::TooLarge)?,
            None => limit,
        };
        Ok(Self {
            remaining,
            exact: declared.is_some(),
        })
    }

    /// Perform one read and at most one write, each bounded by `buffer`.
    /// The reader must return zero only at clean EOF, and report interrupted
    /// framing as an error. The sink must accept the entire slice or fail.
    /// Check cancellation and deadlines on both sides of a potentially
    /// blocking read, including the final EOF probe. The host bounds I/O time.
    pub fn step<E: From<BodyError>>(
        mut self,
        buffer: &mut [u8],
        mut check: impl FnMut() -> Result<(), E>,
        read: impl FnOnce(&mut [u8]) -> Result<usize, E>,
        write: impl FnOnce(&[u8]) -> Result<(), E>,
    ) -> Result<Step, E> {
        check()?;
        if buffer.is_empty() {
            return Err(BodyError::EmptyBuffer.into());
        }
        // One extra byte distinguishes EOF at the cap from an oversized body.
        let allowance = buffer.len().min(self.remaining.saturating_add(1));
        let result = read(&mut buffer[..allowance]);
        check()?;
        let count = result?;
        if count > allowance {
            return Err(BodyError::InvalidRead.into());
        }
        if count == 0 {
            if self.exact && self.remaining != 0 {
                return Err(BodyError::LengthMismatch.into());
            }
            return Ok(Step::Complete);
        }
        if count > self.remaining {
            return Err(if self.exact {
                BodyError::LengthMismatch
            } else {
                BodyError::TooLarge
            }
            .into());
        }
        write(&buffer[..count])?;
        self.remaining -= count;
        Ok(Step::More(self))
    }
}

#[cfg(test)]
mod tests;
