# The control plane of obop.dev: the published image, started as a control plane. Nothing is
# compiled here, so building it on the shared Sliplane server takes a few seconds.
#
# The service that serves obop.dev is a repository build with secrets that only it holds
# (OBOP_SECRET_KEY, SLIPLANE_API_KEY, OBOP_CELL_ADMIN_URL), and Sliplane cannot change a service
# between a repository build and a registry image (the API answers 409). So the service keeps
# building from the repository, and this file is what it builds (docs/DEPLOY.md "The free trial").
#
# `:main` is the moving tag the `image` workflow sets after every push to main. For a control plane
# that must not move on its own, put a commit tag here instead (ghcr.io/spacecorps/obop:<sha>).
#
# The command below is what a plain `docker run` starts. The service on Sliplane also passes it
# as its command, so that it does not depend on this file. The trial, its limits and the
# provisioner are settings of the service (OBOP_TRIAL_DAYS, OBOP_IMAGE, ...); the database is on
# the service's volume.
FROM ghcr.io/spacecorps/obop:main
# Pin each new service to this deployed build, even after :main moves.
ENV OBOP_USE_CONTROL_IMAGE=1
CMD ["obop", "platform", "serve", "--addr", "0.0.0.0:8080", "--static", "/srv/site", "--provisioner", "sliplane", "--db", "sqlite:///data/control.db", "--trust-proxy"]
