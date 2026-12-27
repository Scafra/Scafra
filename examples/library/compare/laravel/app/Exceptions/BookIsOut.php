<?php

namespace App\Exceptions;

use Exception;

class BookIsOut extends Exception
{
    public function render()
    {
        return response()->json([
            'code' => 'book_is_out',
            'detail' => 'Another reader has the book.',
        ], 409);
    }
}
