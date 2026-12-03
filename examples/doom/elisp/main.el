;;; main.el --- Play the dewasm-converted DOOM in an Emacs window  -*- lexical-binding: t; -*-

;; `build.sh` converts `jacobenget/doom.wasm` with dewasm into `doom.el` beside this file.
;; This file implements the ten host imports of that module, and draws its frame as an image.
;; The image is a PPM, a format Emacs displays with no external library.
;;
;; `M-x doom-play` starts the game in a buffer of its own.
;; `doom-play-smoke` is the headless check: it runs in `emacs --batch`.

;;; Code:

(require 'doom)

(defconst doom-play-save-dir ".savegame"
  "The directory the save games go to, relative to `default-directory'.")

;; Emacs reports key presses, and key repeats, but never a key release.
;; So a key counts as held until this many seconds pass without seeing it again.
(defconst doom-play-key-hold 0.4)

(defvar doom-play--frame-offset nil
  "The memory offset of the last frame the game drew, or nil.")
(defvar doom-play--frame-width 0)
(defvar doom-play--frame-height 0)
(defvar doom-play--start (float-time))

(defun doom-play--string (offset length)
  (decode-coding-string (substring doom--mem offset (+ offset length)) 'utf-8))

(defun doom-play--save-path (id)
  (expand-file-name (format "doomsav%d.dsg" id) doom-play-save-dir))

(defun doom-play--read-file (path)
  (with-temp-buffer
    (set-buffer-multibyte nil)
    (insert-file-contents-literally path)
    (buffer-string)))

(defun doom-play--imports (info)
  "The imports of the module; INFO is a function that takes each information message."
  (list
   (cons "console"
         (list (cons "onErrorMessage"
                     (lambda (offset length)
                       (message "doom: %s" (doom-play--string offset length))))
               (cons "onInfoMessage"
                     (lambda (offset length)
                       (funcall info (doom-play--string offset length))))))
   (cons "gameSaving"
         (list (cons "sizeOfSaveGame"
                     (lambda (id)
                       (let ((path (doom-play--save-path id)))
                         (if (file-exists-p path)
                             (file-attribute-size (file-attributes path))
                           0))))
               (cons "readSaveGame"
                     (lambda (id offset)
                       (let ((path (doom-play--save-path id)))
                         (if (not (file-exists-p path))
                             0
                           (let ((bytes (doom-play--read-file path)))
                             (store-substring doom--mem offset bytes)
                             (length bytes))))))
               (cons "writeSaveGame"
                     (lambda (id offset length)
                       (make-directory doom-play-save-dir t)
                       (let ((coding-system-for-write 'binary))
                         (write-region (substring doom--mem offset (+ offset length)) nil
                                       (doom-play--save-path id) nil 'silent))
                       length))))
   ;; Backs the 35 Hz pacing of the game, so it is a real clock, not a stepped one.
   (cons "runtimeControl"
         (list (cons "timeInMilliseconds"
                     (lambda () (truncate (* 1000 (- (float-time) doom-play--start)))))))
   (cons "ui"
         (list (cons "drawFrame" (lambda (offset) (setq doom-play--frame-offset offset) nil))))
   ;; Leaving both WAD imports alone selects the shareware WAD inside the module.
   (cons "loading"
         (list (cons "onGameInit"
                     (lambda (width height)
                       (setq doom-play--frame-width width
                             doom-play--frame-height height)
                       nil))
               (cons "wadSizes" #'ignore)
               (cons "readWads" #'ignore)))))

(defun doom-play--start-game (info)
  (setq doom-play--start (float-time)
        doom-play--frame-offset nil)
  (doom-instantiate (doom-play--imports info))
  (doom-invoke "initGame"))

;;;; The frame as a PPM image

(defun doom-play--ppm (step)
  "The last frame as a binary PPM, taking every STEP-th pixel of each row and column.
The frame is B, G, R, A bytes in memory."
  (let* ((width (/ doom-play--frame-width step))
         (height (/ doom-play--frame-height step))
         (header (format "P6\n%d %d\n255\n" width height))
         (out (make-string (+ (length header) (* 3 width height)) 0))
         (mem doom--mem)
         (q (length header)))
    (store-substring out 0 header)
    (dotimes (y height)
      (let ((p (+ doom-play--frame-offset (* 4 doom-play--frame-width y step))))
        (dotimes (_ width)
          (aset out q (aref mem (+ p 2)))
          (aset out (+ q 1) (aref mem (+ p 1)))
          (aset out (+ q 2) (aref mem p))
          (setq q (+ q 3)
                p (+ p (* 4 step))))))
    out))

;;;; The interactive game

(defvar doom-play--image nil
  "The image the game buffer shows; each frame replaces its data.")
(defvar doom-play--timer nil)
(defvar doom-play--held nil
  "An alist from a key code of the game to the time its hold ends.")
(defvar doom-play--keys nil
  "An alist from a key name to its code in the game.")
(defvar doom-play--ticks nil
  "The times of the recent ticks, newest first, for the rate in the header line.")

(defun doom-play--key-code (name)
  (or (cdr (assq name doom-play--keys))
      (error "No key %s" name)))

(defun doom-play--key-down (code)
  (unless (assq code doom-play--held)
    (doom-invoke "reportKeyDown" code))
  (setf (alist-get code doom-play--held) (+ (float-time) doom-play-key-hold)))

(defun doom-play--expire-keys ()
  (let ((now (float-time)))
    (dolist (entry doom-play--held)
      (when (>= now (cdr entry))
        (doom-invoke "reportKeyUp" (car entry))
        (setq doom-play--held (delq entry doom-play--held))))))

(defmacro doom-play--define-key (map key name)
  `(define-key ,map ,key
               (lambda () (interactive) (doom-play--key-down (doom-play--key-code ',name)))))

(defvar doom-play-mode-map
  (let ((map (make-sparse-keymap)))
    (doom-play--define-key map [up] up)
    (doom-play--define-key map [down] down)
    (doom-play--define-key map [left] left)
    (doom-play--define-key map [right] right)
    (doom-play--define-key map "," strafe-left)
    (doom-play--define-key map "." strafe-right)
    (doom-play--define-key map "f" fire)
    (doom-play--define-key map " " use)
    (doom-play--define-key map [tab] tab)
    (doom-play--define-key map "\t" tab)
    (doom-play--define-key map [escape] escape)
    (doom-play--define-key map [return] enter)
    (doom-play--define-key map "\r" enter)
    (doom-play--define-key map [backspace] backspace)
    (doom-play--define-key map "\d" backspace)
    ;; Other letters and digits are their own codes: `y` confirms, and digits pick weapons.
    (dolist (c (append (number-sequence ?a ?z) (number-sequence ?0 ?9)))
      (unless (memq c '(?f ?q))
        (define-key map (string c)
                    (lambda () (interactive) (doom-play--key-down c)))))
    (define-key map "q" #'doom-play-quit)
    map))

(define-derived-mode doom-play-mode special-mode "DOOM"
  "Major mode of the buffer that plays DOOM."
  (setq-local cursor-type nil)
  (setq-local header-line-format '(:eval (doom-play--status))))

(defun doom-play--status ()
  (let ((n (length doom-play--ticks)))
    (format " %.1f ticks/s   arrows: move  f: fire  SPC: use  ,/.: strafe  TAB: map  q: quit"
            (if (< n 2)
                0.0
              (/ (1- n) (- (car doom-play--ticks) (car (last doom-play--ticks))))))))

(defun doom-play--step (buffer)
  (setq doom-play--timer nil)
  (when (buffer-live-p buffer)
    (doom-play--expire-keys)
    (doom-invoke "tickGame")
    (push (float-time) doom-play--ticks)
    (when (> (length doom-play--ticks) 10)
      (setq doom-play--ticks (butlast doom-play--ticks)))
    (when doom-play--frame-offset
      (setf (image-property doom-play--image :data) (doom-play--ppm 2))
      (image-flush doom-play--image)
      (force-window-update buffer))
    ;; A timer of 0 seconds still lets Emacs read the keys between two ticks.
    (setq doom-play--timer (run-at-time 0 nil #'doom-play--step buffer))))

(defun doom-play ()
  "Play DOOM in the buffer *DOOM*."
  (interactive)
  (unless (display-images-p)
    (user-error "DOOM draws an image, so it needs a graphical frame"))
  (let ((buffer (get-buffer-create "*DOOM*")))
    (switch-to-buffer buffer)
    (doom-play-mode)
    (doom-play--start-game #'ignore)
    (setq doom-play--keys
          (mapcar (lambda (entry) (cons (car entry) (doom-global-get (cdr entry))))
                  '((up . "KEY_UPARROW") (down . "KEY_DOWNARROW")
                    (left . "KEY_LEFTARROW") (right . "KEY_RIGHTARROW")
                    (strafe-left . "KEY_STRAFE_L") (strafe-right . "KEY_STRAFE_R")
                    (fire . "KEY_FIRE") (use . "KEY_USE") (tab . "KEY_TAB")
                    (escape . "KEY_ESCAPE") (enter . "KEY_ENTER")
                    (backspace . "KEY_BACKSPACE"))))
    (setq doom-play--held nil
          doom-play--ticks nil
          doom-play--image (create-image (doom-play--blank) 'pbm t :scale 2))
    (let ((inhibit-read-only t))
      (erase-buffer)
      (insert-image doom-play--image))
    (setq doom-play--timer (run-at-time 0 nil #'doom-play--step buffer))))

(defun doom-play--blank ()
  "A black image the size of the first frame, shown until the game draws one."
  (concat (format "P6\n%d %d\n255\n" (/ doom-play--frame-width 2) (/ doom-play--frame-height 2))
          (make-string (* 3 (/ doom-play--frame-width 2) (/ doom-play--frame-height 2)) 0)))

(defun doom-play-quit ()
  "Stop the game and kill its buffer."
  (interactive)
  (when doom-play--timer
    (cancel-timer doom-play--timer)
    (setq doom-play--timer nil))
  (kill-buffer "*DOOM*"))

;;;; The headless check

(defun doom-play-smoke ()
  "Start the game, tick it 10 times, and write the last frame to screenshot.ppm.
Run it with `emacs --batch'; it ends Emacs with 0 when the frame looks like a game frame."
  (doom-play--start-game (lambda (text) (princ (concat text "\n"))))
  (let ((ticks 10)
        (start (float-time)))
    (dotimes (_ ticks)
      (doom-invoke "tickGame"))
    (let* ((elapsed (- (float-time) start))
           (ppm (and doom-play--frame-offset (doom-play--ppm 1)))
           (colors (and ppm (doom-play--color-count ppm))))
      (princ (format "smoke: ran %d ticks in %.3fs, %.2f ticks/sec\n"
                     ticks elapsed (/ ticks elapsed)))
      (cond ((null ppm)
             (princ "smoke: FAIL: the game drew no frame\n")
             (kill-emacs 1))
            ((< colors 16)
             (princ (format "smoke: FAIL: the frame has only %d colors\n" colors))
             (kill-emacs 1))
            (t
             (let ((coding-system-for-write 'binary))
               (write-region ppm nil "screenshot.ppm" nil 'silent))
             (princ (format "smoke: OK: %dx%d frame with %d colors, wrote screenshot.ppm\n"
                            doom-play--frame-width doom-play--frame-height colors))
             (kill-emacs 0))))))

(defun doom-play--color-count (ppm)
  "The number of different colors in the pixels of PPM, up to 256."
  (let ((seen (make-hash-table))
        (i (- (length ppm) (* 3 doom-play--frame-width doom-play--frame-height))))
    (while (and (< i (length ppm)) (< (hash-table-count seen) 256))
      (puthash (+ (* 65536 (aref ppm i)) (* 256 (aref ppm (+ i 1))) (aref ppm (+ i 2))) t seen)
      (setq i (+ i 3)))
    (hash-table-count seen)))

(provide 'main)

;;; main.el ends here
