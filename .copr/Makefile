# COPR builds the audiovek package from a clone of this repository's
# main branch (package source "SCM", method "make_srpm"). It runs this
# target as root in a Fedora mock chroot with network access:
#
#   make -f .copr/Makefile srpm outdir=<dir> spec=<spec>
#
# The spec names the release tarball of the tag v<Version>, so the
# source package holds the released code, not the clone.

top := $(abspath $(dir $(lastword $(MAKEFILE_LIST)))/..)
spec ?= $(top)/packaging/rpm/audiovek.spec
outdir ?= $(top)/target/srpm
# The tarball stays out of outdir, which then holds only the SRPM.
sourcedir := $(top)/target/copr-sources

.PHONY: srpm
srpm:
	dnf -y install rpmdevtools rpm-build
	mkdir -p '$(outdir)' '$(sourcedir)'
	spectool --get-files --directory '$(sourcedir)' '$(spec)'
	rpmbuild -bs --define '_sourcedir $(sourcedir)' \
		--define '_srcrpmdir $(outdir)' '$(spec)'
