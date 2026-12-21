//! Policy for one explicitly requested OPDS resource. Hosts resolve and
//! validate each URL, enforce any stricter origin pin and own the deadline.
//! Drop the transfer on cancellation or failure. A retry needs a new start.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Feed,
    SearchDescription,
    Acquisition,
}

/// Facts about a validated URL. Always compare scheme, host and effective
/// port against the configured catalog, including on the first request.
#[derive(Clone, Copy)]
pub struct Destination {
    pub catalog_origin: bool,
    pub https: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    ForeignCatalog,
    Downgrade,
    RedirectLimit,
}

/// A single GET and at most five redirects. Each step consumes the preceding
/// permission so a refused hop cannot be skipped or retried with credentials.
pub struct Transfer {
    resource: Resource,
    redirects_left: u8,
    require_https: bool,
    catalog_only_so_far: bool,
}

impl Transfer {
    pub fn start(
        resource: Resource,
        catalog_https: bool,
        first: Destination,
    ) -> Result<Self, Refused> {
        Self {
            resource,
            redirects_left: 5,
            require_https: catalog_https,
            catalog_only_so_far: true,
        }
        .visit(first)
    }

    pub fn redirect(mut self, next: Destination) -> Result<Self, Refused> {
        self.redirects_left = self
            .redirects_left
            .checked_sub(1)
            .ok_or(Refused::RedirectLimit)?;
        self.visit(next)
    }

    fn visit(mut self, target: Destination) -> Result<Self, Refused> {
        if self.require_https && !target.https {
            return Err(Refused::Downgrade);
        }
        if !target.catalog_origin && self.resource != Resource::Acquisition {
            return Err(Refused::ForeignCatalog);
        }
        self.require_https = target.https;
        self.catalog_only_so_far &= target.catalog_origin;
        Ok(self)
    }

    /// Only the catalog's own OPDS credentials are eligible. Once an
    /// acquisition leaves that origin, all remaining hops are anonymous.
    pub fn may_send_credentials(&self) -> bool {
        self.catalog_only_so_far
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: Destination = Destination {
        catalog_origin: true,
        https: true,
    };
    const OTHER: Destination = Destination {
        catalog_origin: false,
        https: true,
    };
    const LOCAL: Destination = Destination {
        catalog_origin: true,
        https: false,
    };

    #[test]
    fn feeds_and_descriptions_require_the_configured_origin_from_the_start() {
        for resource in [Resource::Feed, Resource::SearchDescription] {
            assert_eq!(
                Transfer::start(resource, true, OTHER).err(),
                Some(Refused::ForeignCatalog)
            );
            let get = Transfer::start(resource, true, HOME).unwrap();
            let next = get.redirect(HOME).unwrap();
            assert!(next.may_send_credentials());
            assert_eq!(next.redirect(OTHER).err(), Some(Refused::ForeignCatalog));
        }
    }

    #[test]
    fn leaving_the_catalog_permanently_removes_its_credentials() {
        for first in [HOME, OTHER] {
            let get = Transfer::start(Resource::Acquisition, true, first).unwrap();
            assert_eq!(get.may_send_credentials(), first.catalog_origin);
            let away = get.redirect(OTHER).unwrap();
            assert!(!away.may_send_credentials());
            assert!(!away.redirect(HOME).unwrap().may_send_credentials());
        }
    }

    #[test]
    fn https_is_required_after_an_upgrade_even_when_returning_to_loopback() {
        let remote_http = Destination {
            catalog_origin: false,
            https: false,
        };
        assert_eq!(
            Transfer::start(Resource::Acquisition, true, remote_http).err(),
            Some(Refused::Downgrade)
        );
        let get = Transfer::start(Resource::Acquisition, false, LOCAL).unwrap();
        let secure = get.redirect(OTHER).unwrap();
        assert_eq!(secure.redirect(LOCAL).err(), Some(Refused::Downgrade));
    }

    #[test]
    fn each_resource_has_a_fixed_size_and_an_independent_redirect_limit() {
        // Policy state only. URL storage and HTTP buffers belong to the host.
        assert!(core::mem::size_of::<Transfer>() <= 4);
        for resource in [
            Resource::Feed,
            Resource::SearchDescription,
            Resource::Acquisition,
        ] {
            let mut get = Transfer::start(resource, true, HOME).unwrap();
            for _ in 0..5 {
                get = get.redirect(HOME).unwrap();
                assert!(get.may_send_credentials());
            }
            assert_eq!(get.redirect(HOME).err(), Some(Refused::RedirectLimit));
        }
    }
}
