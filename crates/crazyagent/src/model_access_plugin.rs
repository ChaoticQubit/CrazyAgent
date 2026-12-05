pub(crate) mod gateway;
pub(crate) mod order;
#[cfg(test)]
#[rustfmt::skip]
mod order_reference_tests;
pub(crate) mod pools;
#[cfg(test)]
mod pools_reference_tests;
#[cfg(test)]
mod request_tests;
pub(crate) mod retry;
#[cfg(test)]
mod retry_reference_tests;
pub(crate) mod routing;
#[cfg(test)]
#[rustfmt::skip]
mod routing_reference_tests;
